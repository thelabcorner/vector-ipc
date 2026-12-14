/*
 * Native Windows CancelIoEx fault tests. Deliberately compile the production
 * transport C implementation into this test TU with a LOCAL replacement for
 * CancelIoEx; no production hooks or ABI are added.
 *
 * Modes:
 * 1: cancellation actually succeeds, but API reports ERROR_ACCESS_DENIED
 *    -> terminal IO/CANCEL after kernel settle, NOT reusable timeout.
 * 2: cancellation actually succeeds, but API reports ERROR_NOT_FOUND
 *    -> recoverable WAIT_READABLE timeout, next frame remains usable.
 * 3: cancellation is withheld + reports ERROR_ACCESS_DENIED
 *    -> 25ms settle times out, CANCEL_STUCK with quarantine/poison.
 * 4: cancellation completes, GetOverlappedResult reports BROKEN_PIPE
 *    -> terminal PEER_CLOSED / WAIT_READABLE (not nominal timeout).
 * 5: cancellation completes, GetOverlappedResult reports ACCESS_DENIED
 *    -> terminal ACCESS_DENIED / WAIT_READABLE (not nominal timeout).
 * 6: cancellation completes, test completion shim reports success/0 bytes
 *    -> terminal PEER_CLOSED on read, IO/WRITE_FAULT on blocked write.
 */
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include "vectoripc/vipc.h"
#include <stdio.h>
#include <stdint.h>
#include <string.h>

static volatile LONG g_mode;
static volatile LONG g_interceptions;
static volatile LONG g_settle_error;
/* The former 1ms deadline could expire in GetTickCount64 before issuing a
 * real pending kernel read. A test-only wait shim now reports TIMEOUT only
 * after the exact overlapped event is actually being waited on. */
static HANDLE g_deadline_event;
static volatile LONG g_deadline_hits;

static DWORD WINAPI intercept_wait_for_single_object(
    HANDLE target, DWORD timeout_ms) {
    if (target == g_deadline_event && timeout_ms != 0u
        && InterlockedCompareExchange(&g_deadline_hits, 1, 0) == 0) {
        SetLastError(ERROR_SEM_TIMEOUT);
        return WAIT_TIMEOUT;
    }
    return WaitForSingleObject(target, timeout_ms);
}

static BOOL WINAPI intercept_cancel_io_ex(HANDLE pipe, LPOVERLAPPED pending) {
    LONG mode = InterlockedExchange(&g_mode, 0);
    if (mode != 0) {
        (void)InterlockedIncrement(&g_interceptions);
        if (mode == 4 || mode == 5 || mode == 6) {
            /* Consume the real overlapped cancellation and override only
             * its completion classification in GetOverlappedResult. */
            (void)CancelIoEx(pipe, pending);
            (void)InterlockedExchange(&g_settle_error,
                mode == 4 ? ERROR_BROKEN_PIPE :
                mode == 5 ? ERROR_ACCESS_DENIED : -1);
            return TRUE;
        }
        if (mode == 1 || mode == 2) {
            /* Settle the real kernel request; lie ONLY about the API result. */
            (void)CancelIoEx(pipe, pending);
            SetLastError(mode == 1 ? ERROR_ACCESS_DENIED : ERROR_NOT_FOUND);
            return FALSE;
        }
        /* Withholding cancellation forces the bounded stuck/quarantine leg.
         * The channel closes the handle afterwards, allowing kernel teardown. */
        SetLastError(ERROR_ACCESS_DENIED);
        return FALSE;
    }
    return CancelIoEx(pipe, pending);
}

static BOOL WINAPI intercept_get_overlapped_result(
    HANDLE pipe, LPOVERLAPPED pending, LPDWORD done, BOOL wait) {
    BOOL ok = GetOverlappedResult(pipe, pending, done, wait);
    LONG override = InterlockedExchange(&g_settle_error, 0);
    if (override == -1) {
        *done = 0u;
        return TRUE;
    }
    if (override != 0) {
        SetLastError((DWORD)override);
        return FALSE;
    }
    return ok;
}

#define CancelIoEx intercept_cancel_io_ex
#define GetOverlappedResult intercept_get_overlapped_result
#define WaitForSingleObject intercept_wait_for_single_object
#include "../src/platform/win/vipc_win_pipe.c"
#undef WaitForSingleObject
#undef GetOverlappedResult
#undef CancelIoEx

typedef struct test_pipe {
    vipc_server *server;
    vipc_channel *accepted;
    vipc_channel *client;
    HANDLE accept_thread;
    char endpoint[96];
    vipc_status accept_status;
} test_pipe;

static int failures;
#define VERIFY(condition, text) do { \
    if (!(condition)) { \
        fprintf(stderr, "FAIL: %s (line %d)\n", text, __LINE__); \
        ++failures; \
    } \
} while (0)

static DWORD WINAPI accept_once(LPVOID context) {
    test_pipe *p = (test_pipe *)context;
    vipc_error error;
    p->accept_status = vipc_server_accept(
        p->server, 5000u, &p->accepted, &error);
    return p->accept_status == VIPC_OK ? 0u : 1u;
}

static int pipe_start(test_pipe *p, uint32_t sequence) {
    vipc_error err;
    vipc_status status;
    DWORD ignored;
    memset(p, 0, sizeof(*p));
    (void)sprintf_s(p->endpoint, sizeof(p->endpoint), "rdyfault-%lu-%lu",
        (unsigned long)GetCurrentProcessId(), (unsigned long)sequence);
    status = vipc_server_create(p->endpoint, &p->server, &err);
    if (status != VIPC_OK) return 0;
    p->accept_thread = CreateThread(NULL, 0, accept_once, p, 0, &ignored);
    if (!p->accept_thread) return 0;
    status = vipc_client_connect(p->endpoint, 5000u, &p->client, &err);
    if (status != VIPC_OK) return 0;
    if (WaitForSingleObject(p->accept_thread, 5000u) != WAIT_OBJECT_0)
        return 0;
    return p->accepted != NULL && p->accept_status == VIPC_OK;
}

static void pipe_stop(test_pipe *p) {
    if (p->client) vipc_channel_destroy(p->client);
    if (p->accepted) vipc_channel_destroy(p->accepted);
    if (p->server) vipc_server_destroy(p->server);
    if (p->accept_thread) CloseHandle(p->accept_thread);
    memset(p, 0, sizeof(*p));
}

static int exact_frame_after_timeout(test_pipe *p, uint64_t correlation) {
    vipc_message m, received;
    vipc_error error;
    uint8_t payload[8] = { 0x10u, 0x20u, 0x30u, 0x40u,
                           0x50u, 0x60u, 0x70u, 0x80u };
    uint8_t bytes[8] = { 0u };
    uint32_t size = 0u;
    vipc_status status;
    memset(&m, 0, sizeof(m));
    m.kind = VIPC_KIND_RESPONSE;
    m.flags = VIPC_FLAG_NONE;
    m.operation = VIPC_APP_OPERATION_MIN + 120u;
    m.correlation_id = correlation;
    m.payload_size = (uint32_t)sizeof(payload);
    status = vipc_channel_send(
        p->accepted, &m, payload, 1000u, &error);
    if (status != VIPC_OK) return 0;
    status = vipc_channel_wait_readable(p->client, 1000u, &error);
    if (status != VIPC_OK) return 0;
    status = vipc_channel_wait_readable(p->client, 0u, &error);
    if (status != VIPC_OK) return 0;
    status = vipc_channel_receive(p->client, &received, bytes,
        (uint32_t)sizeof(bytes), &size, 1000u, &error);
    if (status != VIPC_OK) return 0;
    return size == sizeof(bytes) &&
        received.correlation_id == correlation &&
        received.operation == m.operation &&
        memcmp(payload, bytes, sizeof(payload)) == 0;
}

static void run_mode(uint32_t mode) {
    test_pipe p;
    vipc_error err;
    vipc_status status, expected;
    LONG calls_before = InterlockedCompareExchange(&g_interceptions, 0, 0);
    if (!pipe_start(&p, mode)) {
        VERIFY(0, "native fixture accepted both same-user peers");
        return;
    }
    g_deadline_event = p.client->read_event;
    (void)InterlockedExchange(&g_deadline_hits, 0);
    (void)InterlockedExchange(&g_mode, (LONG)mode);
    status = vipc_channel_wait_readable(p.client, 1000u, &err);
    g_deadline_event = NULL;
    VERIFY(InterlockedCompareExchange(&g_deadline_hits, 0, 0) == 1,
        "readiness test reached a genuinely pending native wait");
    expected = mode == 1u ? VIPC_ERR_IO :
        mode == 5u ? VIPC_ERR_ACCESS_DENIED :
        mode == 2u ? VIPC_ERR_TIMEOUT :
        (mode == 4u || mode == 6u) ? VIPC_ERR_PEER_CLOSED : VIPC_ERR_CANCEL_STUCK;
    if (status != expected) {
        fprintf(stderr, "mode=%lu status=%s phase=%s platform=%lu\n",
            (unsigned long)mode, vipc_status_name(status),
            vipc_phase_name(err.phase), (unsigned long)err.platform_code);
    }
    VERIFY(status == expected, "native error injection returns correct class");
    VERIFY(InterlockedCompareExchange(&g_interceptions, 0, 0) - calls_before == 1,
        "one cancellation failure injected into actual pending native read");

    if (mode == 2u) {
        VERIFY(err.phase == VIPC_PHASE_WAIT_READABLE,
            "ERROR_NOT_FOUND after kernel settle is recoverable timeout phase");
        VERIFY(err.platform_code == ERROR_SEM_TIMEOUT,
            "recoverable timeout preserves canonical platform code");
        VERIFY(vipc_channel_is_open(p.client) == 1,
            "recoverable cancellation leaves persistent channel open");
        VERIFY(exact_frame_after_timeout(&p, 0x2002u),
            "reusable channel receives matching frame exactly once");
    } else {
        if (mode == 4u || mode == 5u || mode == 6u) {
            VERIFY(err.phase == VIPC_PHASE_WAIT_READABLE,
                "late terminal settlement retains wait-readable phase");
            VERIFY(err.platform_code == (uint32_t)((mode == 4u || mode == 6u)
                ? ERROR_BROKEN_PIPE : ERROR_ACCESS_DENIED),
                "late terminal settlement preserves native failure code");
        } else {
            VERIFY(err.phase == VIPC_PHASE_CANCEL,
                "fatal native cancellation error is reported as cancel phase");
        }
        VERIFY(vipc_channel_is_open(p.client) == 0,
            "fatal cancellation closes the channel");
        status = vipc_channel_wait_readable(p.client, 1u, &err);
        VERIFY(status == VIPC_ERR_NOT_CONNECTED,
            "poisoned native channel does not resume with a benign timeout");
        if (mode == 1u) {
            VERIFY(err.phase == VIPC_PHASE_WAIT_READABLE,
                "later calls preserve native not-connected phase");
        }
    }
    pipe_stop(&p);
}

/*
 * The original native framed receive/send timeout handler had the same
 * CancelIoEx error-loss flaw as readiness. Unlike readiness, any framed
 * timeout is terminal even when cancellation succeeds: a partial header or
 * payload may have crossed the peer boundary. Test exact error classes,
 * phase and never-reuse after a real pending overlapped header read.
 */
static void run_framed_receive_mode(uint32_t mode) {
    test_pipe p;
    vipc_message received;
    vipc_error err;
    uint8_t payload[8] = { 0u };
    uint32_t received_len = 0u;
    vipc_status status;
    vipc_status expected;
    vipc_phase expected_phase;
    LONG calls_before = InterlockedCompareExchange(&g_interceptions, 0, 0);
    if (!pipe_start(&p, mode + 10u)) {
        VERIFY(0, "framed fault native fixture accepted both same-user peers");
        return;
    }
    g_deadline_event = p.client->read_event;
    (void)InterlockedExchange(&g_deadline_hits, 0);
    (void)InterlockedExchange(&g_mode, (LONG)mode);
    status = vipc_channel_receive(
        p.client, &received, payload, (uint32_t)sizeof(payload),
        &received_len, 1000u, &err);
    g_deadline_event = NULL;
    VERIFY(InterlockedCompareExchange(&g_deadline_hits, 0, 0) == 1,
        "framed receive reached a genuinely pending native header read");
    expected = mode == 1u ? VIPC_ERR_IO :
        mode == 2u ? VIPC_ERR_TIMEOUT :
        mode == 3u ? VIPC_ERR_CANCEL_STUCK :
        (mode == 4u || mode == 6u) ? VIPC_ERR_PEER_CLOSED : VIPC_ERR_ACCESS_DENIED;
    expected_phase = (mode == 1u || mode == 3u)
        ? VIPC_PHASE_CANCEL : VIPC_PHASE_READ_HEADER;
    if (status != expected || err.phase != expected_phase) {
        fprintf(stderr,
            "framed-mode=%lu status=%s phase=%s platform=%lu\n",
            (unsigned long)mode, vipc_status_name(status),
            vipc_phase_name(err.phase), (unsigned long)err.platform_code);
    }
    VERIFY(status == expected,
        "framed recv maps completed cancellation result to correct class");
    VERIFY(err.phase == expected_phase,
        "framed recv preserves cancellation vs IO-phase provenance");
    VERIFY(received_len == 0u,
        "ambiguous framed receive never exposes partial untrusted payload");
    VERIFY(InterlockedCompareExchange(&g_interceptions, 0, 0) - calls_before == 1,
        "framed receive injected exactly one real pending-kernel cancellation");
    VERIFY(vipc_channel_is_open(p.client) == 0,
        "any framed receive timeout or terminal error poisons the channel");
    status = vipc_channel_wait_readable(p.client, 1u, &err);
    VERIFY(status == VIPC_ERR_NOT_CONNECTED,
        "framed receive cancellation never permits ambiguous request replay");
    pipe_stop(&p);
}


/* A full-sized frame against an accepted peer that deliberately never reads
 * reliably leaves the payload WriteFile pending on the real Windows pipe.
 * The kernel-backed CancelIoEx shims therefore exercise the same completion
 * classification on the WRITE_PAYLOAD phase (not just READ_HEADER). */
static void run_framed_send_mode(uint32_t mode) {
    test_pipe p;
    vipc_message sent;
    vipc_error err;
    uint8_t *payload;
    vipc_status status, expected;
    vipc_phase phase;
    LONG before = InterlockedCompareExchange(&g_interceptions, 0, 0);
    if (!pipe_start(&p, mode + 20u)) {
        VERIFY(0, "framed-send fault native pipe accepted both same-user peers");
        return;
    }
    payload = (uint8_t *)HeapAlloc(
        GetProcessHeap(), 0, (SIZE_T)VIPC_MAX_PAYLOAD_BYTES);
    if (!payload) {
        VERIFY(0, "framed-send fault buffer allocated");
        pipe_stop(&p);
        return;
    }
    memset(payload, 0x5Au, VIPC_MAX_PAYLOAD_BYTES);
    memset(&sent, 0, sizeof(sent));
    sent.kind = VIPC_KIND_NOTIFY;
    sent.flags = VIPC_FLAG_NONE;
    sent.operation = VIPC_APP_OPERATION_MIN + 126u;
    sent.correlation_id = (uint64_t)0x6500u + mode;
    sent.payload_size = VIPC_MAX_PAYLOAD_BYTES;
    g_deadline_event = p.client->write_event;
    (void)InterlockedExchange(&g_deadline_hits, 0);
    (void)InterlockedExchange(&g_mode, (LONG)mode);
    status = vipc_channel_send(
        p.client, &sent, payload, 1000u, &err);
    g_deadline_event = NULL;
    VERIFY(InterlockedCompareExchange(&g_deadline_hits, 0, 0) == 1,
        "framed send reached a genuinely pending native payload write");
    expected = mode == 1u ? VIPC_ERR_IO :
        mode == 2u ? VIPC_ERR_TIMEOUT :
        mode == 3u ? VIPC_ERR_CANCEL_STUCK :
        mode == 4u ? VIPC_ERR_PEER_CLOSED :
        mode == 6u ? VIPC_ERR_IO : VIPC_ERR_ACCESS_DENIED;
    phase = (mode == 1u || mode == 3u)
        ? VIPC_PHASE_CANCEL : VIPC_PHASE_WRITE_PAYLOAD;
    if (status != expected || err.phase != phase) {
        fprintf(stderr, "framed-send-mode=%lu status=%s phase=%s platform=%lu\n",
            (unsigned long)mode, vipc_status_name(status),
            vipc_phase_name(err.phase), (unsigned long)err.platform_code);
    }
    VERIFY(status == expected,
        "framed send maps canceled Win32 overlapped payload error correctly");
    VERIFY(err.phase == phase,
        "framed send preserves cancel vs write-payload error provenance");
    if (mode == 6u) {
        VERIFY(err.platform_code == (uint32_t)ERROR_WRITE_FAULT,
            "zero-byte settled write reports WRITE_FAULT, never peer-closed");
    }
    VERIFY(InterlockedCompareExchange(&g_interceptions, 0, 0) - before == 1,
        "framed send injected exactly one pending-kernel write cancellation");
    VERIFY(vipc_channel_is_open(p.client) == 0,
        "framed send never leaves ambiguous delivery on a reusable channel");
    status = vipc_channel_send(p.client, &sent, payload, 1u, &err);
    VERIFY(status == VIPC_ERR_NOT_CONNECTED,
        "framed send never retries ambiguous payload delivery");
    /* Lifetime of the payload is protected until the pending kernel write
     * settles, except in the quarantine case, where freeing this allocation
     * would violate documented ReadFile/WriteFile async pointer rules. */
    if (mode != 3u) (void)HeapFree(GetProcessHeap(), 0, payload);
    pipe_stop(&p);
}


/* Server accept also has an overlapped cancellation deadline. Inject each
 * kernel-result branch once AFTER a real ConnectNamedPipe enters pending. */
static void run_accept_mode(uint32_t mode) {
    char name[96];
    vipc_server *server = NULL;
    vipc_channel *accepted = NULL;
    vipc_error err;
    vipc_status status, expected;
    vipc_phase phase;
    LONG before = InterlockedCompareExchange(&g_interceptions, 0, 0);
    (void)sprintf_s(name, sizeof(name), "acceptfault-%lu-%lu",
        (unsigned long)GetCurrentProcessId(), (unsigned long)mode);
    status = vipc_server_create(name, &server, &err);
    if (status != VIPC_OK) {
        VERIFY(0, "accept fault listener creation");
        return;
    }
    g_deadline_event = server->accept_event;
    (void)InterlockedExchange(&g_deadline_hits, 0);
    (void)InterlockedExchange(&g_mode, (LONG)mode);
    status = vipc_server_accept(server, 1000u, &accepted, &err);
    g_deadline_event = NULL;
    expected = mode == 1u ? VIPC_ERR_IO :
        mode == 2u ? VIPC_ERR_TIMEOUT :
        mode == 3u ? VIPC_ERR_CANCEL_STUCK :
        mode == 4u ? VIPC_ERR_PEER_CLOSED : VIPC_ERR_ACCESS_DENIED;
    phase = mode == 1u || mode == 3u
        ? VIPC_PHASE_CANCEL : VIPC_PHASE_ACCEPT;
    if (status != expected || err.phase != phase) {
        fprintf(stderr, "accept-mode=%lu status=%s phase=%s platform=%lu\n",
            (unsigned long)mode, vipc_status_name(status),
            vipc_phase_name(err.phase), (unsigned long)err.platform_code);
    }
    VERIFY(InterlockedCompareExchange(&g_deadline_hits, 0, 0) == 1,
        "actual overlapped accept entered pending wait before timeout");
    VERIFY(status == expected, "accept returns correct final status");
    VERIFY(err.phase == phase, "accept preserves error phase");
    VERIFY(accepted == NULL, "timed-out accept emits no channel");
    VERIFY(InterlockedCompareExchange(&g_interceptions, 0, 0) - before == 1,
        "exactly one pending accept cancellation injected");
    if (mode == 1u || mode == 3u) {
        VERIFY(server->poisoned != 0, "unexpected cancellation poisons listener");
    } else {
        VERIFY(server->poisoned == 0 && server->listen_pipe != NULL,
            "settled error leaves fresh listener");
    }
    vipc_server_destroy(server);
}

int main(void) {
    run_mode(1u);
    run_mode(2u);
    run_mode(3u);
    run_mode(4u);
    run_mode(5u);
    run_mode(6u);
    run_framed_receive_mode(1u);
    run_framed_receive_mode(2u);
    run_framed_receive_mode(3u);
    run_framed_receive_mode(4u);
    run_framed_receive_mode(5u);
    run_framed_receive_mode(6u);
    run_framed_send_mode(1u);
    run_framed_send_mode(2u);
    run_framed_send_mode(3u);
    run_framed_send_mode(4u);
    run_framed_send_mode(5u);
    run_framed_send_mode(6u);
    run_accept_mode(1u);
    run_accept_mode(2u);
    run_accept_mode(3u);
    run_accept_mode(4u);
    run_accept_mode(5u);
    printf("VectorIPC cancel fault injection: %s (injected=%ld)\n",
        failures ? "FAIL" : "PASS",
        (long)InterlockedCompareExchange(&g_interceptions, 0, 0));
    return failures ? 1 : 0;
}
