/*
 * Windows Task-style readiness cadence: 4 authenticated channels, each
 * waiting 250ms at a time, for up to 300s of wall time. No product process.
 * Executed identically against same-commit canonical and event-prefetch C
 * libraries; no public VectorIPC API changes.
 */
#include "vectoripc/vipc.h"
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MAX_CHANNELS 4u
#define CONNECT_MS 5000u
#define OP_MS 5000u
#define RESPONSE_LEN 16u
#define DEFAULT_SLICE_MS 250u
#define DEFAULT_ROUNDS 40u
#define MAX_BENCH_MS 900000u

typedef struct bench_channel {
    char name[100];
    uint32_t index;
    uint32_t slice_ms;
    uint32_t rounds;
    HANDLE start_event;
    HANDLE accept_thread;
    HANDLE wait_thread;
    vipc_server *server;
    vipc_channel *accepted;
    vipc_channel *client;
    vipc_error first_error;
    vipc_status first_status;
    volatile LONG failed;
    uint32_t timeouts;
    uint64_t cycles_before;
    uint64_t cycles_after;
    double worst_wait_ms;
    double total_wait_ms;
} bench_channel;

static uint64_t ticks100ns(const FILETIME *ft) {
    return ((uint64_t)ft->dwHighDateTime << 32) | ft->dwLowDateTime;
}

static int cpu_times(HANDLE h, uint64_t *result) {
    FILETIME a, b, kernel, user;
    if (!GetProcessTimes(h, &a, &b, &kernel, &user)) return 0;
    *result = ticks100ns(&kernel) + ticks100ns(&user);
    return 1;
}

static int thread_cpu_times(HANDLE h, uint64_t *result) {
    FILETIME a, b, kernel, user;
    if (!GetThreadTimes(h, &a, &b, &kernel, &user)) return 0;
    *result = ticks100ns(&kernel) + ticks100ns(&user);
    return 1;
}

static uint32_t parse_number(const char *s) {
    unsigned long value;
    char *end = NULL;
    if (!s || !*s) return 0u;
    value = strtoul(s, &end, 10);
    if (end == s || *end != '\0' || value == 0ul || value > UINT32_MAX) return 0u;
    return (uint32_t)value;
}

static DWORD WINAPI accept_main(LPVOID context) {
    bench_channel *c = (bench_channel *)context;
    vipc_error err;
    vipc_status status = vipc_server_accept(c->server, CONNECT_MS, &c->accepted, &err);
    if (status != VIPC_OK) {
        c->first_status = status;
        c->first_error = err;
        (void)InterlockedExchange(&c->failed, 1);
        return 1u;
    }
    return 0u;
}

static DWORD WINAPI wait_main(LPVOID context) {
    bench_channel *c = (bench_channel *)context;
    LARGE_INTEGER freq;
    uint32_t i;
    if (!QueryPerformanceFrequency(&freq) || freq.QuadPart == 0) {
        (void)InterlockedExchange(&c->failed, 1);
        return 1u;
    }
    if (WaitForSingleObject(c->start_event, CONNECT_MS) != WAIT_OBJECT_0) {
        (void)InterlockedExchange(&c->failed, 1);
        return 1u;
    }
    for (i = 0u; i < c->rounds; ++i) {
        LARGE_INTEGER before, after;
        vipc_error err;
        vipc_status status;
        double elapsed_ms;
        QueryPerformanceCounter(&before);
        status = vipc_channel_wait_readable(c->client, c->slice_ms, &err);
        QueryPerformanceCounter(&after);
        elapsed_ms = (double)(after.QuadPart - before.QuadPart)
            * 1000.0 / (double)freq.QuadPart;
        c->total_wait_ms += elapsed_ms;
        if (elapsed_ms > c->worst_wait_ms) c->worst_wait_ms = elapsed_ms;
        if (status != VIPC_ERR_TIMEOUT ||
            err.phase != VIPC_PHASE_WAIT_READABLE ||
            !vipc_channel_is_open(c->client)) {
            c->first_error = err;
            c->first_status = status;
            (void)InterlockedExchange(&c->failed, 1);
            break;
        }
        ++c->timeouts;
    }
    return c->failed ? 1u : 0u;
}

static int verify_post_idle_frame(bench_channel *c) {
    uint8_t payload[RESPONSE_LEN];
    uint8_t received[RESPONSE_LEN];
    vipc_error err;
    vipc_message message, observed;
    uint32_t received_len = 0u;
    vipc_status status;
    uint32_t j;
    memset(&message, 0, sizeof(message));
    message.kind = VIPC_KIND_RESPONSE;
    message.flags = VIPC_FLAG_NONE;
    message.operation = VIPC_APP_OPERATION_MIN + 252u;
    message.correlation_id = (uint64_t)0x12340000u + c->index;
    message.payload_size = RESPONSE_LEN;
    for (j = 0; j < RESPONSE_LEN; ++j)
        payload[j] = (uint8_t)(c->index * 31u + j);
    status = vipc_channel_send(c->accepted, &message, payload, OP_MS, &err);
    if (status != VIPC_OK) {
        fprintf(stderr, "post-idle send[%u]: %s\n", c->index, vipc_status_name(status));
        return 0;
    }
    status = vipc_channel_wait_readable(c->client, OP_MS, &err);
    if (status != VIPC_OK) {
        fprintf(stderr, "post-idle ready[%u]: %s\n", c->index, vipc_status_name(status));
        return 0;
    }
    /* Querying readiness repeatedly must not lose a prefetched byte. */
    status = vipc_channel_wait_readable(c->client, 0u, &err);
    if (status != VIPC_OK) return 0;
    status = vipc_channel_receive(
        c->client, &observed, received, RESPONSE_LEN, &received_len, OP_MS, &err);
    if (status != VIPC_OK || received_len != RESPONSE_LEN ||
        observed.operation != message.operation ||
        observed.correlation_id != message.correlation_id ||
        observed.kind != VIPC_KIND_RESPONSE ||
        memcmp(payload, received, RESPONSE_LEN) != 0) {
        fprintf(stderr, "post-idle frame[%u]: %s\n", c->index, vipc_status_name(status));
        return 0;
    }
    /* The prefetched byte cannot outlive the frame it belonged to. */
    status = vipc_channel_wait_readable(c->client, 0u, &err);
    return status == VIPC_ERR_TIMEOUT && vipc_channel_is_open(c->client);
}

int main(int argc, char **argv) {
    uint32_t slice_ms = DEFAULT_SLICE_MS, rounds = DEFAULT_ROUNDS, count = MAX_CHANNELS;
    double budget = 2.0, process_cpu_ms = 0.0, waiter_cpu_ms = 0.0, wall_ms;
    uint64_t process_start = 0u, process_end = 0u;
    uint64_t process_cycle_start = 0u, process_cycle_end = 0u;
    uint64_t total_waiter_cycles = 0u;
    int cycle_metric_available = 1;
    ULONGLONG begin, finish;
    bench_channel channels[MAX_CHANNELS];
    HANDLE start_event = NULL;
    uint32_t i;
    int failures = 0, can_destroy = 1;
    if (argc > 5) {
        fprintf(stderr, "usage: readiness_slice_bench [slice-ms] [rounds] [channels] [cpu-budget-percent]\n");
        return 2;
    }
    if (argc > 1) slice_ms = parse_number(argv[1]);
    if (argc > 2) rounds = parse_number(argv[2]);
    if (argc > 3) count = parse_number(argv[3]);
    if (argc > 4 && sscanf_s(argv[4], "%lf", &budget) != 1) budget = -1.0;
    if (slice_ms == 0u || rounds == 0u || count == 0u || count > MAX_CHANNELS ||
        (uint64_t)slice_ms * rounds > MAX_BENCH_MS || budget <= 0.0) {
        fprintf(stderr, "invalid bounded readiness parameters\n");
        return 2;
    }

    memset(channels, 0, sizeof(channels));
    start_event = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!start_event) return 2;
    for (i = 0u; i < count; ++i) {
        vipc_error err;
        vipc_status status;
        DWORD thread_id = 0u;
        bench_channel *c = &channels[i];
        c->index = i;
        c->slice_ms = slice_ms;
        c->rounds = rounds;
        c->start_event = start_event;
        (void)sprintf_s(c->name, sizeof(c->name), "slice-%lu-%llu-%lu",
            (unsigned long)GetCurrentProcessId(),
            (unsigned long long)GetTickCount64(), (unsigned long)i);
        status = vipc_server_create(c->name, &c->server, &err);
        if (status != VIPC_OK) { ++failures; break; }
        c->accept_thread = CreateThread(NULL, 0, accept_main, c, 0, &thread_id);
        if (!c->accept_thread) { ++failures; break; }
        status = vipc_client_connect(c->name, CONNECT_MS, &c->client, &err);
        if (status != VIPC_OK) { ++failures; break; }
        if (WaitForSingleObject(c->accept_thread, CONNECT_MS) != WAIT_OBJECT_0 ||
            c->failed || !c->accepted) {
            ++failures;
            break;
        }
    }
    if (!failures) {
        for (i = 0u; i < count; ++i) {
            DWORD thread_id = 0u;
            channels[i].wait_thread = CreateThread(
                NULL, 0, wait_main, &channels[i], 0, &thread_id);
            if (!channels[i].wait_thread) { ++failures; break; }
        }
    }
    if (!failures && !cpu_times(GetCurrentProcess(), &process_start)) ++failures;
    /* Cycle counters provide sub-tick activity comparisons but NOT CPU
     * duration. Microsoft's QueryThreadCycleTime docs prohibit converting
     * returned cycles to elapsed time (frequency may vary). */
    if (!QueryProcessCycleTime(GetCurrentProcess(), &process_cycle_start))
        cycle_metric_available = 0;
    for (i = 0u; i < count; ++i) {
        if (channels[i].wait_thread && !QueryThreadCycleTime(
                channels[i].wait_thread, &channels[i].cycles_before))
            cycle_metric_available = 0;
    }
    begin = GetTickCount64();
    (void)SetEvent(start_event);
    if (!failures) {
        for (i = 0u; i < count; ++i) {
            uint64_t thread100ns = 0u;
            bench_channel *c = &channels[i];
            DWORD max_wait = (DWORD)((uint64_t)slice_ms * rounds + 30000u);
            if (WaitForSingleObject(c->wait_thread, max_wait) != WAIT_OBJECT_0) {
                fprintf(stderr, "waiter[%u] exceeded bounded join deadline\n", i);
                ++failures;
                can_destroy = 0;
            } else {
                if (!thread_cpu_times(c->wait_thread, &thread100ns)) ++failures;
                waiter_cpu_ms += (double)thread100ns / 10000.0;
                if (!QueryThreadCycleTime(c->wait_thread, &c->cycles_after))
                    cycle_metric_available = 0;
                else if (c->cycles_after >= c->cycles_before)
                    total_waiter_cycles += c->cycles_after - c->cycles_before;
                else cycle_metric_available = 0;
                if (c->failed || c->timeouts != rounds) {
                    fprintf(stderr, "waiter[%u] got %u/%u timeouts, status=%s phase=%s\n",
                        i, c->timeouts, rounds, vipc_status_name(c->first_status),
                        vipc_phase_name(c->first_error.phase));
                    ++failures;
                }
            }
        }
    }
    finish = GetTickCount64();
    if (!cpu_times(GetCurrentProcess(), &process_end)) ++failures;
    if (!QueryProcessCycleTime(GetCurrentProcess(), &process_cycle_end))
        cycle_metric_available = 0;
    wall_ms = (double)(finish - begin);
    process_cpu_ms = (double)(process_end - process_start) / 10000.0;
    printf("Task-style readiness slices: channels=%u slice_ms=%u rounds_per_channel=%u total=%u\n",
        count, slice_ms, rounds, count * rounds);
    for (i = 0u; i < count; ++i) {
        printf("  channel[%u] timeouts=%u max_wait_ms=%.3f mean_wait_ms=%.3f\n",
            i, channels[i].timeouts, channels[i].worst_wait_ms,
            channels[i].timeouts
                ? channels[i].total_wait_ms / channels[i].timeouts : 0.0);
    }
    printf("  wall_ms=%.3f process_cpu_ms=%.3f waiter_cpu_ms=%.3f\n",
        wall_ms, process_cpu_ms, waiter_cpu_ms);
    if (cycle_metric_available && process_cycle_end >= process_cycle_start) {
        printf("  process_active_cycles=%llu waiter_active_cycles=%llu"
            " (RAW CPU cycles; NOT milliseconds or percent)\n",
            (unsigned long long)(process_cycle_end - process_cycle_start),
            (unsigned long long)total_waiter_cycles);
    } else {
        printf("  process_active_cycles=unavailable waiter_active_cycles=unavailable\n");
    }
    if (wall_ms > 0.0) {
        printf("  process_cpu_one_core_percent=%.5f waiter_cpu_one_core_percent=%.5f budget=%.3f\n",
            process_cpu_ms / wall_ms * 100.0,
            waiter_cpu_ms / wall_ms * 100.0, budget);
        if (process_cpu_ms / wall_ms * 100.0 > budget) ++failures;
    } else ++failures;
    if (can_destroy && !failures) {
        for (i = 0u; i < count; ++i)
            if (!verify_post_idle_frame(&channels[i])) ++failures;
    }
    if (can_destroy) {
        for (i = 0u; i < count; ++i) {
            bench_channel *c = &channels[i];
            if (c->client) vipc_channel_destroy(c->client);
            if (c->accepted) vipc_channel_destroy(c->accepted);
            if (c->server) vipc_server_destroy(c->server);
            if (c->wait_thread) CloseHandle(c->wait_thread);
            if (c->accept_thread) CloseHandle(c->accept_thread);
        }
    } else {
        fprintf(stderr, "pending kernel/worker state; intentionally leaving channel storage intact until process exit\n");
    }
    CloseHandle(start_event);
    printf("Task-style readiness slice benchmark: %s\n", failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
