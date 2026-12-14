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
 * 7/8: cancellation settles, but shim reports success with 2 or UINT_MAX
 *    bytes for a one-byte readiness read (or > requested framed segment):
 *    must return IO/INVALID_DATA in original I/O phase, never TIMEOUT.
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
/* Wave11: deterministically simulate the writer's poison/pipe close just
 * as an overlapped readiness wait is about to return to its reader. */
struct vipc_channel;
static void poison_channel(struct vipc_channel *channel);
static struct vipc_channel *g_poison_target;
static HANDLE g_poison_event;
static HANDLE g_revoked_pipe;
static volatile LONG g_poison_hits;
static volatile LONG g_stale_result_queries;
static volatile LONG g_stale_cancel_queries;
static volatile LONG g_poison_wait_timeout;

/* Deterministic real-API-call overlap: the GetOverlappedResult hook runs
 * INSIDE the production shared pipe lease. Its concurrent writer cannot
 * close that numeric handle until the Win32 completion query finishes. */
static struct vipc_channel *g_midcall_channel;
static HANDLE g_midcall_pipe;
static HANDLE g_midcall_writer_started;
static HANDLE g_midcall_writer_finished;
static HANDLE g_midcall_writer_thread;
static volatile LONG g_midcall_hit;
static volatile LONG g_midcall_lease_valid;

static DWORD WINAPI midcall_writer_main(LPVOID unused) {
    (void)unused;
    (void)SetEvent(g_midcall_writer_started);
    poison_channel(g_midcall_channel);
    (void)SetEvent(g_midcall_writer_finished);
    return 0u;
}

static DWORD WINAPI intercept_wait_for_single_object(
    HANDLE target, DWORD timeout_ms) {
    if (target == g_poison_event && timeout_ms != 0u
        && InterlockedCompareExchange(&g_poison_hits, 1, 0) == 0) {
        poison_channel(g_poison_target);
        return InterlockedCompareExchange(&g_poison_wait_timeout, 0, 0)
            ? WAIT_TIMEOUT : WAIT_OBJECT_0;
    }
    if (target == g_deadline_event && timeout_ms != 0u
        && InterlockedCompareExchange(&g_deadline_hits, 1, 0) == 0) {
        SetLastError(ERROR_SEM_TIMEOUT);
        return WAIT_TIMEOUT;
    }
    return WaitForSingleObject(target, timeout_ms);
}

static BOOL WINAPI intercept_cancel_io_ex(HANDLE pipe, LPOVERLAPPED pending) {
    LONG mode;
    if (g_revoked_pipe && g_revoked_pipe == pipe) {
        (void)InterlockedIncrement(&g_stale_cancel_queries);
    }
    mode = InterlockedExchange(&g_mode, 0);
    if (mode != 0) {
        (void)InterlockedIncrement(&g_interceptions);
        if (mode == 4 || mode == 5 || mode == 6 || mode == 7 || mode == 8) {
            /* Consume the real overlapped cancellation and override only
             * its completion classification in GetOverlappedResult. */
            (void)CancelIoEx(pipe, pending);
            (void)InterlockedExchange(&g_settle_error,
                mode == 4 ? ERROR_BROKEN_PIPE :
                mode == 5 ? ERROR_ACCESS_DENIED :
                mode == 7 ? -2 : mode == 8 ? -3 : -1);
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
    BOOL ok;
    if (g_midcall_channel && g_midcall_pipe == pipe &&
        InterlockedCompareExchange(&g_midcall_hit, 1, 0) == 0) {
        DWORD flags = 0u;
        DWORD writer_id = 0u;
        g_midcall_writer_thread = CreateThread(
            NULL, 0, midcall_writer_main, NULL, 0, &writer_id);
        if (g_midcall_writer_thread &&
            WaitForSingleObject(g_midcall_writer_started, 1000u)
                == WAIT_OBJECT_0) {
            /* The writer marks poisoned before attempting exclusive close.
             * A read operation inside its SHARED lease must retain its
             * kernel HANDLE until GetOverlappedResult returns. */
            Sleep(15u);
            if (WaitForSingleObject(g_midcall_writer_finished, 0u)
                    == WAIT_TIMEOUT &&
                GetHandleInformation(pipe, &flags)) {
                (void)InterlockedExchange(&g_midcall_lease_valid, 1);
            }
        }
    }
    if (g_revoked_pipe && g_revoked_pipe == pipe) {
        (void)InterlockedIncrement(&g_stale_result_queries);
    }
    LONG override;
    ok = GetOverlappedResult(pipe, pending, done, wait);
    override = InterlockedExchange(&g_settle_error, 0);
    if (override == -1 || override == -2 || override == -3) {
        *done = override == -1 ? 0u :
            override == -2 ? 2u : UINT32_MAX;
        return TRUE;
    }
    if (override != 0) {
        SetLastError((DWORD)override);
        return FALSE;
    }
    return ok;
}

/* Test-only allocation failure: verify pre-header reservation cannot emit
 * an incomplete frame when HeapReAlloc rejects staging growth. The macros
 * below affect only this test translation unit, never production symbols. */
static volatile LONG g_fail_next_heap_allocation;
static volatile LONG g_heap_failures;
static volatile LONG g_realloc_calls;
static LPVOID WINAPI intercept_heap_alloc(HANDLE heap, DWORD flags, SIZE_T length) {
    if (InterlockedCompareExchange(&g_fail_next_heap_allocation, 0, 1) == 1) {
        (void)InterlockedIncrement(&g_heap_failures);
        SetLastError(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    return HeapAlloc(heap, flags, length);
}
static LPVOID WINAPI intercept_heap_realloc(
    HANDLE heap, DWORD flags, LPVOID previous, SIZE_T length) {
    (void)InterlockedIncrement(&g_realloc_calls);
    if (InterlockedCompareExchange(&g_fail_next_heap_allocation, 0, 1) == 1) {
        (void)InterlockedIncrement(&g_heap_failures);
        SetLastError(ERROR_NOT_ENOUGH_MEMORY);
        return NULL;
    }
    return HeapReAlloc(heap, flags, previous, length);
}

static LPVOID g_expected_prefetch_buffer;
static LPDWORD g_expected_prefetch_done;
static volatile LONG g_prefetch_count_pointer_verified;
static LPVOID g_expected_frame_read_buffer;
static LPDWORD g_expected_frame_read_done;
static LPVOID g_expected_frame_write_buffer;
static LPDWORD g_expected_frame_write_done;
static volatile LONG g_frame_read_count_verified;
static volatile LONG g_frame_write_count_verified;
/* Set exactly once by a fault test; one ReadFile/WriteFile returns TRUE
 * with a fabricated completion count, without touching the real pipe. */
static volatile LONG g_corrupt_completion; /* 1 read+1, 2 write+1, 3 read UINT32_MAX, 4 write UINT32_MAX */
static volatile LONG g_corrupt_hits;
static BOOL WINAPI intercept_read_file(
    HANDLE pipe, LPVOID buffer, DWORD length, LPDWORD done, LPOVERLAPPED pending) {
    if (buffer == g_expected_prefetch_buffer && length == 1u && pending) {
        (void)InterlockedExchange(&g_prefetch_count_pointer_verified,
            done == g_expected_prefetch_done ? 1 : -1);
    }
    if (buffer == g_expected_frame_read_buffer && pending) {
        (void)InterlockedExchange(&g_frame_read_count_verified,
            done == g_expected_frame_read_done ? 1 : -1);
    }
    if (InterlockedCompareExchange(&g_corrupt_completion, 0, 1) == 1) {
        *done = length + 1u;
        (void)InterlockedIncrement(&g_corrupt_hits);
        return TRUE;
    }
    if (InterlockedCompareExchange(&g_corrupt_completion, 0, 3) == 3) {
        *done = UINT32_MAX;
        (void)InterlockedIncrement(&g_corrupt_hits);
        return TRUE;
    }
    return ReadFile(pipe, buffer, length, done, pending);
}
static BOOL WINAPI intercept_write_file(
    HANDLE pipe, LPCVOID buffer, DWORD length, LPDWORD done, LPOVERLAPPED pending) {
    if (buffer == g_expected_frame_write_buffer && pending) {
        (void)InterlockedExchange(&g_frame_write_count_verified,
            done == g_expected_frame_write_done ? 1 : -1);
    }
    if (InterlockedCompareExchange(&g_corrupt_completion, 0, 2) == 2) {
        *done = length + 1u;
        (void)InterlockedIncrement(&g_corrupt_hits);
        return TRUE;
    }
    if (InterlockedCompareExchange(&g_corrupt_completion, 0, 4) == 4) {
        *done = UINT32_MAX;
        (void)InterlockedIncrement(&g_corrupt_hits);
        return TRUE;
    }
    return WriteFile(pipe, buffer, length, done, pending);
}

#define HeapAlloc intercept_heap_alloc
#define HeapReAlloc intercept_heap_realloc
#define ReadFile intercept_read_file
#define WriteFile intercept_write_file
#define CancelIoEx intercept_cancel_io_ex
#define GetOverlappedResult intercept_get_overlapped_result
#define WaitForSingleObject intercept_wait_for_single_object
#include "../src/platform/win/vipc_win_pipe.c"
#undef WaitForSingleObject
#undef GetOverlappedResult
#undef CancelIoEx
#undef ReadFile
#undef WriteFile
#undef HeapReAlloc
#undef HeapAlloc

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
    g_expected_prefetch_buffer = &p.client->prefetched_byte;
    g_expected_prefetch_done = &p.client->read_io_done;
    (void)InterlockedExchange(&g_prefetch_count_pointer_verified, 0);
    (void)InterlockedExchange(&g_deadline_hits, 0);
    (void)InterlockedExchange(&g_mode, (LONG)mode);
    status = vipc_channel_wait_readable(p.client, 1000u, &err);
    g_deadline_event = NULL;
    g_expected_prefetch_buffer = NULL;
    g_expected_prefetch_done = NULL;
    VERIFY(InterlockedCompareExchange(&g_prefetch_count_pointer_verified, 0, 0) == 1,
        "readiness native ReadFile uses channel-resident completion DWORD");
    VERIFY(InterlockedCompareExchange(&g_deadline_hits, 0, 0) == 1,
        "readiness test reached a genuinely pending native wait");
    expected = (mode == 1u || mode == 7u || mode == 8u) ? VIPC_ERR_IO :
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
        if (mode == 4u || mode == 5u || mode == 6u || mode == 7u || mode == 8u) {
            VERIFY(err.phase == VIPC_PHASE_WAIT_READABLE,
                "late terminal settlement retains wait-readable phase");
            VERIFY(err.platform_code == (uint32_t)((mode == 7u || mode == 8u)
                ? ERROR_INVALID_DATA :
                (mode == 4u || mode == 6u) ? ERROR_BROKEN_PIPE : ERROR_ACCESS_DENIED),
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
    expected = (mode == 1u || mode == 8u) ? VIPC_ERR_IO :
        mode == 2u ? VIPC_ERR_TIMEOUT :
        mode == 3u ? VIPC_ERR_CANCEL_STUCK :
        (mode == 4u || mode == 6u) ? VIPC_ERR_PEER_CLOSED : VIPC_ERR_ACCESS_DENIED;
    expected_phase = (mode == 1u || mode == 3u)
        ? VIPC_PHASE_CANCEL : VIPC_PHASE_READ_HEADER;
    if (mode == 8u)
        VERIFY(err.platform_code == ERROR_INVALID_DATA,
            "oversized framed read settlement reports INVALID_DATA");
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
    VERIFY(p.client->read_io_buffer != NULL &&
        p.client->read_io_capacity >= VIPC_WIRE_HEADER_SIZE,
        "pending read owns stable channel-resident header staging");
    VERIFY(p.client->read_io_buffer != (void *)payload &&
        p.client->read_io_buffer != (void *)&received,
        "pending read never writes into the caller's stack or payload");
    VERIFY(InterlockedCompareExchange(&g_interceptions, 0, 0) - calls_before == 1,
        "framed receive injected exactly one real pending-kernel cancellation");
    VERIFY(vipc_channel_is_open(p.client) == 0,
        "any framed receive timeout or terminal error poisons the channel");
    status = vipc_channel_wait_readable(p.client, 1u, &err);
    VERIFY(status == VIPC_ERR_NOT_CONNECTED,
        "framed receive cancellation never permits ambiguous request replay");
    if (mode == 3u) {
        LONG original_pending = InterlockedCompareExchange(
            &p.client->read_pending, 0, 0);
        status = vipc_channel_receive(p.client, &received, payload,
            (uint32_t)sizeof(payload), &received_len, 1u, &err);
        VERIFY(status == VIPC_ERR_NOT_CONNECTED,
            "poisoned receive refuses a new same-direction operation");
        VERIFY(InterlockedCompareExchange(
            &p.client->read_pending, 0, 0) == original_pending,
            "poisoned receive preserves prior unsettled IO quarantine flag");
    }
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
    expected = (mode == 1u || mode == 8u) ? VIPC_ERR_IO :
        mode == 2u ? VIPC_ERR_TIMEOUT :
        mode == 3u ? VIPC_ERR_CANCEL_STUCK :
        mode == 4u ? VIPC_ERR_PEER_CLOSED :
        mode == 6u ? VIPC_ERR_IO : VIPC_ERR_ACCESS_DENIED;
    phase = (mode == 1u || mode == 3u)
        ? VIPC_PHASE_CANCEL : VIPC_PHASE_WRITE_PAYLOAD;
    if (mode == 8u)
        VERIFY(err.platform_code == ERROR_INVALID_DATA,
            "oversized framed write settlement reports INVALID_DATA");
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
    VERIFY(p.client->write_io_buffer != NULL &&
        p.client->write_io_capacity == VIPC_IO_STAGE_CHUNK_BYTES,
        "pending payload write uses bounded channel-resident storage");
    VERIFY(p.client->write_io_buffer != (void *)payload,
        "pending kernel write never borrows the caller's heap buffer");
    VERIFY(p.client->write_io_buffer != NULL &&
        memcmp(p.client->write_io_buffer, payload, 32u) == 0,
        "staged pending write retains the original caller payload");
    {
        LONG original_pending = InterlockedCompareExchange(
            &p.client->write_pending, 0, 0);
        status = vipc_channel_send(p.client, &sent, payload, 1u, &err);
        VERIFY(status == VIPC_ERR_NOT_CONNECTED,
            "framed send never retries ambiguous payload delivery");
        VERIFY(InterlockedCompareExchange(
            &p.client->write_pending, 0, 0) == original_pending,
            "rejected poisoned write preserves prior unsettled quarantine");
    }
    /* Even CANCEL_STUCK must return ownership to the caller immediately:
     * the kernel references channel-owned staging, never this allocation.
     * Previously the test intentionally leaked caller payload for mode 3. */
    (void)HeapFree(GetProcessHeap(), 0, payload);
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

/*
 * Wave11 W11-1: a simultaneous writer poison can close channel->pipe while
 * the reader is waiting on its pending 1-byte OVERLAPPED. The test intercepts
 * the exact kernel-event wait, performs the same channel poison transition
 * as a writer send failure, then returns either a wake or a timeout. Never
 * query/cancel the numeric handle after it was revoked. A later receive must
 * fail NOT_CONNECTED, not expose a stale/foreign completion.
 */
static void run_writer_poison_during_read_wait(int timeout_leg) {
    test_pipe p;
    vipc_error err;
    vipc_status status;
    if (!pipe_start(&p, timeout_leg ? 71u : 70u)) {
        VERIFY(0, "concurrent-poison test accepted same-user peers");
        return;
    }
    g_deadline_event = NULL;
    g_revoked_pipe = p.client->pipe;
    g_poison_target = p.client;
    g_poison_event = p.client->read_event;
    (void)InterlockedExchange(&g_poison_hits, 0);
    (void)InterlockedExchange(&g_stale_result_queries, 0);
    (void)InterlockedExchange(&g_stale_cancel_queries, 0);
    (void)InterlockedExchange(&g_poison_wait_timeout, timeout_leg ? 1 : 0);

    status = vipc_channel_wait_readable(p.client, 1000u, &err);
    g_poison_event = NULL;
    g_poison_target = NULL;
    g_revoked_pipe = NULL;
    (void)InterlockedExchange(&g_poison_wait_timeout, 0);

    VERIFY(InterlockedCompareExchange(&g_poison_hits, 0, 0) == 1,
        "writer poison happened inside an actual pending readiness wait");
    VERIFY(status == VIPC_ERR_NOT_CONNECTED,
        "revoked-read readiness returns terminal NOT_CONNECTED, never TIMEOUT");
    VERIFY(err.phase == VIPC_PHASE_WAIT_READABLE,
        "revoked-read reports WAIT_READABLE provenance");
    VERIFY(err.platform_code == ERROR_INVALID_HANDLE,
        "revoked-read reports canonical INVALID_HANDLE platform code");
    VERIFY(InterlockedCompareExchange(&g_stale_result_queries, 0, 0) == 0,
        "no GetOverlappedResult queries revoked numeric HANDLE after wake");
    VERIFY(InterlockedCompareExchange(&g_stale_cancel_queries, 0, 0) == 0,
        "no CancelIoEx queries revoked numeric HANDLE after timeout");
    VERIFY(vipc_channel_is_open(p.client) == 0,
        "writer-poisoned channel stays terminal for all future reads");
    status = vipc_channel_wait_readable(p.client, 10u, &err);
    VERIFY(status == VIPC_ERR_NOT_CONNECTED,
        "revoked pipe never resumes a stale prefetch or misleading timeout");
    pipe_stop(&p);
}

/* The exact close boundary must wait for any in-flight OS syscall.
 * A writer sets poisoned while the reader holds the shared lease; it MUST
 * be unable to exchange/close the numeric HANDLE until that lease releases. */
typedef struct close_lease_context {
    vipc_channel *channel;
    HANDLE started;
    HANDLE finished;
} close_lease_context;

static DWORD WINAPI close_during_shared_lease(LPVOID opaque) {
    close_lease_context *context = (close_lease_context *)opaque;
    (void)SetEvent(context->started);
    poison_channel(context->channel);
    (void)SetEvent(context->finished);
    return 0u;
}

static void run_close_blocked_by_lease(void) {
    test_pipe p;
    close_lease_context context;
    HANDLE thread;
    DWORD thread_id = 0u;
    HANDLE original;
    DWORD flags = 0u;
    unsigned attempts = 0u;
    vipc_error err;
    vipc_status result;
    if (!pipe_start(&p, 90u)) {
        VERIFY(0, "lease close fixture peers accepted");
        return;
    }
    memset(&context, 0, sizeof(context));
    context.channel = p.client;
    context.started = CreateEventW(NULL, TRUE, FALSE, NULL);
    context.finished = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!context.started || !context.finished) {
        VERIFY(0, "lease close events allocated");
        if (context.started) CloseHandle(context.started);
        if (context.finished) CloseHandle(context.finished);
        pipe_stop(&p);
        return;
    }
    original = p.client->pipe;
    AcquireSRWLockShared(&p.client->pipe_lifetime_lock);
    thread = CreateThread(NULL, 0, close_during_shared_lease,
        &context, 0, &thread_id);
    if (!thread) {
        VERIFY(0, "lease close writer launched");
        ReleaseSRWLockShared(&p.client->pipe_lifetime_lock);
        CloseHandle(context.started);
        CloseHandle(context.finished);
        pipe_stop(&p);
        return;
    }
    VERIFY(WaitForSingleObject(context.started, 1500u) == WAIT_OBJECT_0,
        "writer thread entered before shared read lease ended");
    while (InterlockedCompareExchange(&p.client->poisoned, 0, 0) == 0
            && attempts++ < 300u) {
        Sleep(1u);
    }
    VERIFY(InterlockedCompareExchange(&p.client->poisoned, 0, 0) == 1,
        "writer marked channel poisoned while shared lease active");
    VERIFY(WaitForSingleObject(context.finished, 0u) == WAIT_TIMEOUT,
        "writer cannot complete close while shared pipe lease exists");
    VERIFY(p.client->pipe == original,
        "writer cannot steal/recycle numeric pipe HANDLE during system call");
    VERIFY(GetHandleInformation(original, &flags),
        "kernel handle remains valid until in-flight syscall lease ends");
    ReleaseSRWLockShared(&p.client->pipe_lifetime_lock);
    VERIFY(WaitForSingleObject(context.finished, 1500u) == WAIT_OBJECT_0,
        "writer completes close after read lease releases");
    VERIFY(p.client->pipe == NULL,
        "writer closes pipe exactly once after exclusive lease acquisition");
    result = vipc_channel_wait_readable(p.client, 0u, &err);
    VERIFY(result == VIPC_ERR_NOT_CONNECTED,
        "post-close readiness permanently returns NOT_CONNECTED");
    (void)WaitForSingleObject(thread, 1500u);
    CloseHandle(thread);
    CloseHandle(context.started);
    CloseHandle(context.finished);
    pipe_stop(&p);
}

typedef struct midcall_readiness_context {
    vipc_channel *channel;
    vipc_status result;
    vipc_error error;
} midcall_readiness_context;

static DWORD WINAPI midcall_reader_main(LPVOID opaque) {
    midcall_readiness_context *context = (midcall_readiness_context *)opaque;
    context->result = vipc_channel_wait_readable(
        context->channel, 2000u, &context->error);
    return 0u;
}

/* The writer tries to close while the production GetOverlappedResult hook
 * itself is executing under a shared lifetime lease. The numeric handle
 * must be usable inside the hooked Win32 call and closed immediately after
 * the final guard releases. This detects the check-to-use race directly. */
static void run_writer_close_during_kernel_result(void) {
    test_pipe p;
    midcall_readiness_context context;
    HANDLE reader = NULL;
    DWORD reader_id = 0u;
    unsigned spins = 0u;
    vipc_message message;
    vipc_error error;
    vipc_status sent;
    uint8_t payload[8] = { 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u };
    if (!pipe_start(&p, 92u)) {
        VERIFY(0, "midcall fixture accepted real same-user peers");
        return;
    }
    memset(&context, 0, sizeof(context));
    memset(&message, 0, sizeof(message));
    context.channel = p.client;
    g_midcall_channel = p.client;
    g_midcall_pipe = p.client->pipe;
    g_midcall_writer_thread = NULL;
    g_midcall_writer_started = CreateEventW(NULL, TRUE, FALSE, NULL);
    g_midcall_writer_finished = CreateEventW(NULL, TRUE, FALSE, NULL);
    (void)InterlockedExchange(&g_midcall_hit, 0);
    (void)InterlockedExchange(&g_midcall_lease_valid, 0);
    if (!g_midcall_writer_started || !g_midcall_writer_finished) {
        VERIFY(0, "midcall synchronization events created");
        g_midcall_channel = NULL;
        if (g_midcall_writer_started) CloseHandle(g_midcall_writer_started);
        if (g_midcall_writer_finished) CloseHandle(g_midcall_writer_finished);
        pipe_stop(&p);
        return;
    }
    reader = CreateThread(NULL, 0, midcall_reader_main,
        &context, 0, &reader_id);
    if (!reader) {
        VERIFY(0, "midcall readiness worker started");
        g_midcall_channel = NULL;
        CloseHandle(g_midcall_writer_started);
        CloseHandle(g_midcall_writer_finished);
        pipe_stop(&p);
        return;
    }
    while (InterlockedCompareExchange(&p.client->read_pending, 0, 0) == 0
            && spins++ < 400u) {
        Sleep(1u);
    }
    VERIFY(InterlockedCompareExchange(&p.client->read_pending, 0, 0) == 1,
        "real 1-byte overlapped read pending before sending peer frame");
    message.kind = VIPC_KIND_NOTIFY;
    message.flags = VIPC_FLAG_NONE;
    message.operation = VIPC_APP_OPERATION_MIN + 219u;
    message.correlation_id = 0x199911u;
    message.payload_size = (uint32_t)sizeof(payload);
    sent = vipc_channel_send(
        p.accepted, &message, payload, 1000u, &error);
    VERIFY(sent == VIPC_OK,
        "real peer can complete read while writer attempts handle close");
    VERIFY(WaitForSingleObject(reader, 3000u) == WAIT_OBJECT_0,
        "midcall reader exits after guarded native result");
    if (g_midcall_writer_thread) {
        VERIFY(WaitForSingleObject(
                g_midcall_writer_finished, 1500u) == WAIT_OBJECT_0,
            "poisoning writer proceeds after shared kernel result releases");
        (void)WaitForSingleObject(g_midcall_writer_thread, 1000u);
        CloseHandle(g_midcall_writer_thread);
    }
    g_midcall_channel = NULL;
    g_midcall_pipe = NULL;
    VERIFY(InterlockedCompareExchange(&g_midcall_hit, 0, 0) == 1,
        "real GetOverlappedResult was intercepted inside the guarded lease");
    VERIFY(InterlockedCompareExchange(&g_midcall_lease_valid, 0, 0) == 1,
        "writer cannot close/reuse numeric HANDLE inside result syscall");
    VERIFY(context.result == VIPC_ERR_NOT_CONNECTED,
        "readiness observes concurrent writer revocation as terminal");
    VERIFY(context.error.phase == VIPC_PHASE_WAIT_READABLE,
        "concurrent close retains readiness error provenance");
    VERIFY(vipc_channel_is_open(p.client) == 0,
        "final poisoned channel cannot be reused");
    CloseHandle(reader);
    CloseHandle(g_midcall_writer_started);
    CloseHandle(g_midcall_writer_finished);
    g_midcall_writer_started = NULL;
    g_midcall_writer_finished = NULL;
    pipe_stop(&p);
}

/* Stable staging should allocate only when a larger operation is needed.
 * After warm-up, repeated framed requests reuse the same read/write memory
 * and preserve the wire bytes, including a growth transition. */
static void run_staging_reuse(void) {
    test_pipe p;
    void *read_first;
    void *write_first;
    void *read_grown;
    void *write_grown;
    DWORD read_first_capacity;
    DWORD write_first_capacity;
    LONG realloc_after_warm;
    LONG realloc_after_growth;
    uint8_t large[256];
    uint8_t copy[256] = { 0u };
    vipc_message sent = { 0 }, received = { 0 };
    vipc_error error;
    vipc_status status;
    uint32_t received_size = 0u;
    uint32_t i;
    if (!pipe_start(&p, 120u)) {
        VERIFY(0, "staging reuse fixture peers accepted");
        return;
    }
    VERIFY(exact_frame_after_timeout(&p, 0x1201u),
        "warm staging frame delivered exactly");
    read_first = p.client->read_io_buffer;
    write_first = p.accepted->write_io_buffer;
    read_first_capacity = p.client->read_io_capacity;
    write_first_capacity = p.accepted->write_io_capacity;
    realloc_after_warm = InterlockedCompareExchange(&g_realloc_calls, 0, 0);
    VERIFY(read_first != NULL && write_first != NULL,
        "warm framed request allocated channel-owned buffers");
    g_expected_frame_read_buffer = read_first;
    g_expected_frame_read_done = &p.client->read_io_done;
    g_expected_frame_write_buffer = write_first;
    g_expected_frame_write_done = &p.accepted->write_io_done;
    (void)InterlockedExchange(&g_frame_read_count_verified, 0);
    (void)InterlockedExchange(&g_frame_write_count_verified, 0);
    VERIFY(exact_frame_after_timeout(&p, 0x1202u),
        "second equal-size frame delivered exactly");
    VERIFY(InterlockedCompareExchange(&g_frame_read_count_verified, 0, 0) == 1 &&
        InterlockedCompareExchange(&g_frame_write_count_verified, 0, 0) == 1,
        "framed ReadFile/WriteFile use channel-owned completion DWORDs");
    g_expected_frame_read_buffer = NULL;
    g_expected_frame_read_done = NULL;
    g_expected_frame_write_buffer = NULL;
    g_expected_frame_write_done = NULL;
    VERIFY(InterlockedCompareExchange(&g_realloc_calls, 0, 0) == realloc_after_warm,
        "warm equal-size requests perform zero HeapReAlloc calls");
    VERIFY(read_first == p.client->read_io_buffer &&
        write_first == p.accepted->write_io_buffer &&
        read_first_capacity == p.client->read_io_capacity &&
        write_first_capacity == p.accepted->write_io_capacity,
        "equal-size frames reuse both allocation pointers without growth");
    for (i = 0u; i < sizeof(large); ++i) large[i] = (uint8_t)i;
    sent.kind = VIPC_KIND_RESPONSE;
    sent.flags = VIPC_FLAG_NONE;
    sent.operation = VIPC_APP_OPERATION_MIN + 120u;
    sent.correlation_id = 0x1203u;
    sent.payload_size = (uint32_t)sizeof(large);
    status = vipc_channel_send(p.accepted, &sent, large, 1000u, &error);
    VERIFY(status == VIPC_OK, "large stage-growth frame sent");
    if (status == VIPC_OK) {
        status = vipc_channel_receive(p.client, &received, copy,
            (uint32_t)sizeof(copy), &received_size, 1000u, &error);
        VERIFY(status == VIPC_OK && received_size == sizeof(large) &&
            received.correlation_id == sent.correlation_id &&
            memcmp(large, copy, sizeof(large)) == 0,
            "grown staging returns exact 256-byte payload");
    }
    VERIFY(p.client->read_io_capacity >= sizeof(large) &&
        p.accepted->write_io_capacity >= sizeof(large),
        "staging capacities grow for the larger payload");
    read_grown = p.client->read_io_buffer;
    write_grown = p.accepted->write_io_buffer;
    realloc_after_growth = InterlockedCompareExchange(&g_realloc_calls, 0, 0);
    VERIFY(exact_frame_after_timeout(&p, 0x1204u),
        "small frame remains correct after staging growth");
    VERIFY(InterlockedCompareExchange(&g_realloc_calls, 0, 0) == realloc_after_growth,
        "returning to smaller frames triggers no staging reallocation");
    VERIFY(read_grown == p.client->read_io_buffer &&
        write_grown == p.accepted->write_io_buffer &&
        p.client->read_io_capacity >= sizeof(large) &&
        p.accepted->write_io_capacity >= sizeof(large),
        "larger warmed stage buffers remain reusable without shrinking");
    pipe_stop(&p);
}

/* Exceed staging cap by several chunks. The sender and receiver must run
 * concurrently because a named pipe is not a 1 MiB mailbox. */
typedef struct staged_large_send {
    vipc_channel *channel;
    uint8_t *bytes;
    uint32_t size;
    vipc_status status;
} staged_large_send;

static DWORD WINAPI send_large_frame(LPVOID context) {
    staged_large_send *job = (staged_large_send *)context;
    vipc_message msg = { 0 };
    vipc_error error;
    msg.kind = VIPC_KIND_NOTIFY;
    msg.operation = VIPC_APP_OPERATION_MIN + 130u;
    msg.correlation_id = 0x190014u;
    msg.payload_size = job->size;
    job->status = vipc_channel_send(job->channel, &msg, job->bytes,
        10000u, &error);
    return 0u;
}

static void run_multi_chunk_staging(void) {
    test_pipe p;
    staged_large_send job;
    vipc_message received = { 0 };
    vipc_error error;
    uint8_t *actual = NULL;
    HANDLE worker = NULL;
    uint32_t received_size = 0u;
    DWORD worker_id;
    DWORD worker_result;
    uint32_t index;
    const uint32_t size = VIPC_IO_STAGE_CHUNK_BYTES * 4u + 37u;
    if (!pipe_start(&p, 122u)) {
        VERIFY(0, "large-frame staging fixture accepts peers");
        return;
    }
    memset(&job, 0, sizeof(job));
    job.channel = p.accepted;
    job.size = size;
    job.status = VIPC_ERR_INTERNAL;
    job.bytes = (uint8_t *)HeapAlloc(GetProcessHeap(), 0, size);
    actual = (uint8_t *)HeapAlloc(GetProcessHeap(), 0, size);
    if (!job.bytes || !actual) {
        VERIFY(0, "multi-chunk test allocates caller-owned buffers");
        goto cleanup;
    }
    for (index = 0u; index < size; index++)
        job.bytes[index] = (uint8_t)(index ^ (index >> 8));
    worker = CreateThread(NULL, 0, send_large_frame, &job, 0, &worker_id);
    if (!worker) {
        VERIFY(0, "large-frame sender thread started");
        goto cleanup;
    }
    VERIFY(vipc_channel_receive(p.client, &received, actual, size,
        &received_size, 10000u, &error) == VIPC_OK &&
        received_size == size &&
        received.correlation_id == 0x190014u &&
        memcmp(actual, job.bytes, size) == 0,
        "1MiB+37 multi-chunk frame transmitted exactly without reordering");
    worker_result = WaitForSingleObject(worker, 10000u);
    VERIFY(worker_result == WAIT_OBJECT_0 && job.status == VIPC_OK,
        "large-frame sender completes successfully");
    VERIFY(p.client->read_io_capacity <= VIPC_IO_STAGE_CHUNK_BYTES &&
        p.accepted->write_io_capacity <= VIPC_IO_STAGE_CHUNK_BYTES &&
        p.client->read_io_capacity > 0u &&
        p.accepted->write_io_capacity > 0u,
        "per-channel stage high-water is capped at 256 KiB per direction");
cleanup:
    if (worker) {
        (void)WaitForSingleObject(worker, 10000u);
        CloseHandle(worker);
    }
    if (job.bytes) (void)HeapFree(GetProcessHeap(), 0, job.bytes);
    if (actual) (void)HeapFree(GetProcessHeap(), 0, actual);
    pipe_stop(&p);
}

/* A stage expansion allocation failure must happen BEFORE any framed
 * header bytes escape. Recovery after the OOM should deliver exactly one
 * complete frame on the original channel. */
static void run_preheader_oom(void) {
    test_pipe p;
    vipc_message sent = { 0 }, received = { 0 };
    vipc_error error;
    uint8_t payload[1024], actual[1024] = { 0u };
    uint32_t received_size = 0u;
    DWORD old_capacity;
    vipc_status status;
    LONG old_failures;
    uint32_t i;
    if (!pipe_start(&p, 123u)) {
        VERIFY(0, "preflight OOM fixture accepts peers");
        return;
    }
    VERIFY(exact_frame_after_timeout(&p, 0x1205u),
        "warm-small frame prepares a reallocation-only OOM");
    old_capacity = p.accepted->write_io_capacity;
    VERIFY(old_capacity < sizeof(payload),
        "preflight test starts with smaller stage reservation");
    for (i = 0u; i < sizeof(payload); ++i) payload[i] = (uint8_t)(i ^ 0x63u);
    sent.kind = VIPC_KIND_NOTIFY;
    sent.operation = VIPC_APP_OPERATION_MIN + 131u;
    sent.correlation_id = 0x1206u;
    sent.payload_size = (uint32_t)sizeof(payload);
    old_failures = InterlockedCompareExchange(&g_heap_failures, 0, 0);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 1);
    status = vipc_channel_send(p.accepted, &sent, payload, 1000u, &error);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 0);
    VERIFY(status == VIPC_ERR_OUT_OF_MEMORY &&
        error.phase == VIPC_PHASE_WRITE_PAYLOAD,
        "staging expansion OOM fails before header transmission");
    VERIFY(InterlockedCompareExchange(&g_heap_failures, 0, 0) - old_failures == 1,
        "exactly one preflight HeapReAlloc was deliberately rejected");
    VERIFY(p.accepted->write_io_capacity == old_capacity &&
        vipc_channel_is_open(p.accepted) == 1,
        "preflight OOM does not lose old buffer or poison channel");
    status = vipc_channel_wait_readable(p.client, 0u, &error);
    VERIFY(status == VIPC_ERR_TIMEOUT,
        "preflight OOM never emits a partial header onto the wire");
    status = vipc_channel_send(p.accepted, &sent, payload, 1000u, &error);
    VERIFY(status == VIPC_OK, "complete frame can be retried after OOM");
    if (status == VIPC_OK) {
        status = vipc_channel_receive(p.client, &received, actual,
            (uint32_t)sizeof(actual), &received_size, 1000u, &error);
        VERIFY(status == VIPC_OK && received_size == sizeof(payload) &&
            received.correlation_id == sent.correlation_id &&
            memcmp(payload, actual, sizeof(payload)) == 0,
            "single recovered frame matches full original payload");
    }
    pipe_stop(&p);
}

/* A nonconforming Win32 completion count is not permitted to advance a
 * frame offset or report a valid payload. These are test-only injected
 * counts: the real Windows named-pipe API never legitimately overreports. */
static void run_oversized_completion_rejected(void) {
    uint32_t mode;
    for (mode = 1u; mode <= 4u; ++mode) {
        test_pipe p;
        vipc_error err;
        vipc_status status;
        vipc_message message = { 0 };
        uint8_t actual[8] = { 0u };
        uint32_t count = 0u;
        LONG hits_before;
        if (!pipe_start(&p, 130u + mode)) {
            VERIFY(0, "oversized-completion fixture peers accepted");
            continue;
        }
        message.kind = VIPC_KIND_NOTIFY;
        message.operation = VIPC_APP_OPERATION_MIN + 132u;
        message.correlation_id = 0x2200u + mode;
        message.payload_size = 0u;
        hits_before = InterlockedCompareExchange(&g_corrupt_hits, 0, 0);
        (void)InterlockedExchange(&g_corrupt_completion, (LONG)mode);
        if (mode == 1u || mode == 3u) {
            status = vipc_channel_receive(p.client, &message, actual,
                (uint32_t)sizeof(actual), &count, 1000u, &err);
            VERIFY(err.phase == VIPC_PHASE_READ_HEADER,
                "invalid read completion preserves header phase");
            VERIFY(count == 0u,
                "invalid read completion never reports received payload");
        } else {
            status = vipc_channel_send(p.accepted, &message, NULL,
                1000u, &err);
            VERIFY(err.phase == VIPC_PHASE_WRITE_HEADER,
                "invalid write completion preserves header phase");
        }
        (void)InterlockedExchange(&g_corrupt_completion, 0);
        VERIFY(status == VIPC_ERR_IO && err.platform_code == ERROR_INVALID_DATA,
            "oversized or wrapped completion fails closed with INVALID_DATA");
        VERIFY(InterlockedCompareExchange(&g_corrupt_hits, 0, 0) - hits_before == 1,
            "exactly one malformed completion was injected");
        VERIFY(vipc_channel_is_open(mode == 1u || mode == 3u ? p.client : p.accepted) == 0,
            "malformed native completion permanently poisons framed channel");
        pipe_stop(&p);
    }
}

/* A failure before the first ReadFile does not consume the frame: like the
 * write preflight, it must permit a later retry. A failure after consuming
 * a header must poison so a partially received frame is never replayed. */
static void run_receive_header_oom_boundaries(void) {
    test_pipe p;
    vipc_message frame = { 0 }, received = { 0 };
    vipc_error err;
    vipc_status status;
    uint8_t input[1024], output[1024] = { 0u };
    uint32_t size = 0u;
    void *stage = NULL;
    LONG hits_before;
    if (!pipe_start(&p, 135u)) {
        VERIFY(0, "read-header preflight OOM fixture peers accepted");
        return;
    }
    hits_before = InterlockedCompareExchange(&g_heap_failures, 0, 0);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 1);
    status = vipc_channel_receive(p.client, &received, output,
        (uint32_t)sizeof(output), &size, 1000u, &err);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 0);
    VERIFY(status == VIPC_ERR_OUT_OF_MEMORY && err.phase == VIPC_PHASE_READ_HEADER &&
        size == 0u && vipc_channel_is_open(p.client) == 1,
        "first receive HeapAlloc OOM is retryable and consumes no header bytes");
    VERIFY(InterlockedCompareExchange(&g_heap_failures, 0, 0) - hits_before == 1,
        "one initial read-stage HeapAlloc was rejected");
    VERIFY(exact_frame_after_timeout(&p, 0x2242u),
        "receive after preheader OOM returns one intact recovered frame");
    pipe_stop(&p);

    if (!pipe_start(&p, 136u)) {
        VERIFY(0, "read-payload post-header OOM fixture peers accepted");
        return;
    }
    status = ensure_io_buffer(p.client, 1, VIPC_WIRE_HEADER_SIZE,
        &stage, VIPC_PHASE_READ_HEADER, &err);
    VERIFY(status == VIPC_OK && p.client->read_io_capacity < sizeof(input),
        "payload growth fixture preallocates only the header stage");
    memset(input, 0x3Au, sizeof(input));
    frame.kind = VIPC_KIND_NOTIFY;
    frame.operation = VIPC_APP_OPERATION_MIN + 132u;
    frame.correlation_id = 0x2243u;
    frame.payload_size = (uint32_t)sizeof(input);
    status = vipc_channel_send(p.accepted, &frame, input, 1000u, &err);
    VERIFY(status == VIPC_OK, "fixture buffers full frame before payload OOM");
    hits_before = InterlockedCompareExchange(&g_heap_failures, 0, 0);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 1);
    status = vipc_channel_receive(p.client, &received, output,
        (uint32_t)sizeof(output), &size, 1000u, &err);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 0);
    VERIFY(status == VIPC_ERR_OUT_OF_MEMORY && err.phase == VIPC_PHASE_READ_PAYLOAD &&
        vipc_channel_is_open(p.client) == 0 && size == 0u,
        "payload-stage OOM after header consumption is terminal");
    VERIFY(InterlockedCompareExchange(&g_heap_failures, 0, 0) - hits_before == 1,
        "exactly one read payload-stage HeapReAlloc was rejected");
    pipe_stop(&p);
}

typedef struct prefetch_oom_wait_context {
    vipc_channel *channel;
    vipc_status result;
    vipc_error error;
} prefetch_oom_wait_context;

static DWORD WINAPI prefetch_oom_wait_main(LPVOID opaque) {
    prefetch_oom_wait_context *context = (prefetch_oom_wait_context *)opaque;
    context->result = vipc_channel_wait_readable(
        context->channel, 5000u, &context->error);
    return 0u;
}

/* A readiness wait may have already transferred one wire byte into the
 * private channel-owned prefetch slot before receive preflight HeapAlloc
 * fails. Retry must neither discard nor duplicate that first header byte. */
static void run_prefetched_header_oom_recovery(void) {
    test_pipe p;
    vipc_message m = { 0 }, received = { 0 };
    vipc_error err;
    uint8_t body[8] = { 9u, 7u, 5u, 3u, 1u, 2u, 4u, 6u };
    uint8_t copied[8];
    uint32_t copied_size = 0u;
    vipc_status status;
    LONG failures_before;
    prefetch_oom_wait_context waiting;
    HANDLE reader;
    DWORD reader_id = 0u;
    unsigned spins = 0u;
    if (!pipe_start(&p, 140u)) {
        VERIFY(0, "prefetch OOM fixture accepted native peers");
        return;
    }
    m.kind = VIPC_KIND_NOTIFY;
    m.operation = VIPC_APP_OPERATION_MIN + 133u;
    m.correlation_id = 0x140014u;
    m.payload_size = (uint32_t)sizeof(body);
    memset(&waiting, 0, sizeof(waiting));
    waiting.channel = p.client;
    reader = CreateThread(NULL, 0, prefetch_oom_wait_main,
        &waiting, 0, &reader_id);
    if (!reader) {
        VERIFY(0, "prefetch readiness worker launched");
        pipe_stop(&p);
        return;
    }
    while (InterlockedCompareExchange(&p.client->read_pending, 0, 0) == 0
            && spins++ < 400u) Sleep(1u);
    VERIFY(InterlockedCompareExchange(&p.client->read_pending, 0, 0) == 1,
        "prefetch test entered the true pending one-byte overlapped read");
    status = vipc_channel_send(p.accepted, &m, body, 1000u, &err);
    VERIFY(status == VIPC_OK, "prefetch OOM sends intact wire frame");
    VERIFY(WaitForSingleObject(reader, 5000u) == WAIT_OBJECT_0,
        "prefetch readiness worker settled after peer sent frame");
    CloseHandle(reader);
    status = waiting.result;
    VERIFY(status == VIPC_OK && p.client->prefetched_valid == 1 &&
        p.client->read_io_buffer == NULL,
        "readiness prefetches one byte before header stage allocation");
    memset(copied, 0xA5, sizeof(copied));
    failures_before = InterlockedCompareExchange(&g_heap_failures, 0, 0);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 1);
    status = vipc_channel_receive(p.client, &received, copied,
        (uint32_t)sizeof(copied), &copied_size, 1000u, &err);
    (void)InterlockedExchange(&g_fail_next_heap_allocation, 0);
    VERIFY(status == VIPC_ERR_OUT_OF_MEMORY && err.phase == VIPC_PHASE_READ_HEADER &&
        vipc_channel_is_open(p.client) == 1 &&
        p.client->prefetched_valid == 1 && copied_size == 0u &&
        InterlockedCompareExchange(&p.client->read_busy, 0, 0) == 0,
        "header OOM retains prefetched byte and safely releases read busy slot");
    VERIFY(InterlockedCompareExchange(&g_heap_failures, 0, 0) - failures_before == 1,
        "precisely one prefetched header stage HeapAlloc was rejected");
    VERIFY(copied[0] == 0xA5u && copied[7] == 0xA5u,
        "failed preflight does not touch caller output memory");
    status = vipc_channel_receive(p.client, &received, copied,
        (uint32_t)sizeof(copied), &copied_size, 1000u, &err);
    VERIFY(status == VIPC_OK && copied_size == sizeof(body) &&
        received.correlation_id == m.correlation_id &&
        received.operation == m.operation &&
        memcmp(copied, body, sizeof(body)) == 0 &&
        p.client->prefetched_valid == 0,
        "recovering prefetch OOM delivers exact one-time header and payload");
    pipe_stop(&p);
}

int main(void) {
    run_prefetched_header_oom_recovery();
    run_oversized_completion_rejected();
    run_receive_header_oom_boundaries();
    run_preheader_oom();
    run_multi_chunk_staging();
    run_staging_reuse();
    run_writer_close_during_kernel_result();
    run_close_blocked_by_lease();
    run_writer_poison_during_read_wait(0);
    run_writer_poison_during_read_wait(1);
    run_mode(1u);
    run_mode(2u);
    run_mode(3u);
    run_mode(4u);
    run_mode(5u);
    run_mode(6u);
    run_mode(7u);
    run_mode(8u);
    run_framed_receive_mode(1u);
    run_framed_receive_mode(2u);
    run_framed_receive_mode(3u);
    run_framed_receive_mode(4u);
    run_framed_receive_mode(5u);
    run_framed_receive_mode(6u);
    run_framed_receive_mode(8u);
    run_framed_send_mode(1u);
    run_framed_send_mode(2u);
    run_framed_send_mode(3u);
    run_framed_send_mode(4u);
    run_framed_send_mode(5u);
    run_framed_send_mode(6u);
    run_framed_send_mode(8u);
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
