# VectorIPC native readiness — Task-cadence and error-race evidence

**2026-12-13. Isolated experimental Windows worktrees; NOT a Task vendor change, released upstream version or Task transport certification.**

## Source chain / reproducibility

- Baseline: `/webstormprojects/vector-ipc-readiness-baseline`, detached from upstream `daf0d4f955b30fa6786181642caa036e3dc81b7d`. Native `src/platform/win/vipc_win_pipe.c` byte-unchanged relative to Task's pinned C source SHA-256 `D387773A6FF510A866D5D4C3C1C768DE4E7B19B359C67A8D161664AEB4DEF1EE`.
- Variant: `/webstormprojects/vector-ipc-readiness-poc`, same parent commit, only the latter's native C implementation changed. **Final SHA-256 `A47B7BF1992FD75A4ED134E741A0D876D7E3FF16A4DF08650A1713400BD4C13F`.**
- Both worktrees build the **identical** `benchmarks/readiness_slice_bench.c` test source, SHA-256 `46B02132B8F0A25FFF58E780F9DB4B53D0FF3CFC022A218ABB5E34EE18BE155F`; no patched Task code or product process involved. All tests compile with Visual Studio MSVC 19.44, release x64, `/W4 /WX /sdl /guard:cf`.
- The common benchmark creates exactly four distinct local same-user named pipe endpoints, four accepted channels and four concurrent native waiter threads; each thread does 250ms `vipc_channel_wait_readable` operations repeatedly, asserts `VIPC_ERR_TIMEOUT`, `WAIT_READABLE` phase and `is_open=1`. Post-idle, every connection receives a uniquely correlated 16-byte frame, repeated `wait_readable(0)` before receive sees readiness and post-receive empty `wait_readable(0)` times out. No re-opening to conceal channel poison.
- The unmodified Task application still defaults to **legacy** transport and has VectorIPC feature OFF. The benchmark tests the native primitive, not Task's AgentAccess dispatcher or WebView2 UI.

## Measured Task-like 250ms idle cadence

### Short ABBA (40 slices per channel, 160 native waits per run)

Runs executed serially, with no simultaneous benchmark processes. A = original native `PeekNamedPipe` + `Sleep(2)`, B = event-driven 1-byte overlapped prefetch, both using the exact SHA-matched benchmark source.

| Order | Mode | Total native waits | Wall | Raw process CPU cycles | Result |
|---|---|---:|---:|---:|---|
| A1 | Baseline | 160 | 10,000 ms | 214,433,562 | PASS |
| B1 | Event-driven | 160 | 10,437 ms | 26,604,102 | PASS |
| B2 | Event-driven | 160 | 10,437 ms | 26,400,696 | PASS |
| A2 | Baseline | 160 | 10,000 ms | 205,210,614 | PASS |

Average baseline **209,822,088** cycles; event-driven **26,502,399** cycles. The variant used **7.92× fewer raw measured process CPU cycles** in this short idle-cadence ABBA. These counters are **CPU activity evidence, NOT durations or CPU percentages**. Official Microsoft `QueryThreadCycleTime` documentation explicitly warns not to convert cycles to elapsed time because cycle frequency varies. Per-run `GetProcessTimes` CPU percentage was noisy/quantized (baseline 0.78125%, 0.46875%; variant 0.0%, 0.14971%). All four runs met the 2%-one-core CPU budget; do not average raw cycles into milliseconds.

### Longer 60s cadence per build (240 slices × four channels)

| Metric | Original A | Variant B |
|---|---:|---:|
| Wait outcomes | 960/960 `TIMEOUT` | 960/960 `TIMEOUT` |
| Frame verification after idle | PASS, all four | PASS, all four |
| Mean actual duration of a requested 250ms wait | 250.226 ms | 261.697 ms |
| Maximum observed wait duration | 264.579 ms | 265.371 ms |
| Overall run wall | 60,047 ms | 62,813 ms |
| `GetProcessTimes` reported CPU use | 0.26021% one core | 0.00000% one core (quantized; NOT literal zero) |
| 2%-one-core idle CPU gate | PASS | PASS |

The variant has ~11.5ms mean deadline overshoot under this timing configuration. That is a measured tradeoff, not free latency: repeated `CancelIoEx` + settlement at 250ms wait deadlines can round up to a scheduler tick. Task's worker shutdown bound must include **250ms slice + up to 25ms settle + scheduler variation**, even though wake on actual data is much faster. `GetProcessTimes` percentages for these isolated short-to-medium runs are not stable enough to claim a numerical CPU-speedup; the raw-cycle ABBA separately supports lower CPU activity.

### Separate native wakeup and 300s idle qualification

Previously, identical source-base long-idle experiments (before the final A47 race-classification patch, which does not change the ordinary-success fastpath) measured canonical readiness wake median **7.992ms / p95 14.616ms**, variant **0.023ms / p95 0.032ms**, 121/121 correct each; and a single-channel five-minute native idle with five 60s waits and post-idle 121/121 exact frames, median **0.025ms / p95 0.048ms**, 2% CPU budget PASS. **Those are not four-channel 300-second cadence numbers on final A47 source.** Task full B6 and the 300s×4-channel/cpu-saturation target remain separate adoption gates.

## Additional correctness closure on final native source

The initial prefetch design had an important **late-settlement classification flaw**. After a nominal wait deadline, a successful `CancelIoEx` could race with peer teardown: `GetOverlappedResult` could report `ERROR_BROKEN_PIPE`, `ERROR_ACCESS_DENIED` or another error, yet an older prototype returned a reusable `VIPC_ERR_TIMEOUT` because it only differentiated zero-byte success from timeout. Final source now maps all settled errors except `ERROR_OPERATION_ABORTED` through `map_io_error` under `VIPC_PHASE_WAIT_READABLE`. Genuine `ERROR_OPERATION_ABORTED` produces reusable `TIMEOUT`; peer closure produces terminal `PEER_CLOSED`; access denial produces terminal `ACCESS_DENIED`.

The test-only `tests/readiness_cancel_faults.c` includes actual Windows transport C directly in a dedicated translation unit with local `CancelIoEx` / `GetOverlappedResult` substitutes (no production fault injection). Five cases: failed CancelIoEx with settled I/O ⇒ `IO/CANCEL`; false `ERROR_NOT_FOUND` ⇒ reusable `TIMEOUT` and a matching subsequent native frame; deliberately unsettled kernel read ⇒ `CANCEL_STUCK/CANCEL` and poison/quarantine; late broken pipe ⇒ `PEER_CLOSED/WAIT_READABLE`; late access denial ⇒ `ACCESS_DENIED/WAIT_READABLE`. **Five cases PASS**, and `ctest --repeat until-fail:100` against the native test **EXIT 0, 100 consecutive passes**. CTest full current native build **13/13 PASS**, with installed C/C++ package consumer smoke PASS. The abnormal `CANCEL_STUCK` branch may quarantine a small channel object rather than free still-kernel-owned memory — deliberate safety behavior, not an ordinary leak.

## Engineering disposition / remaining release gates

The experimental source is technically promising and passed the current compiled native tests. Independent architecture review approves **research only**, not adoption. Before changing the Task vendor source or version: native and security peer review of final `A47B7BF...C13F` error-race fix; document expanded `wait_readable` failure statuses and phase semantics (draft `docs/READINESS_EVENT_CONTRACT_DRAFT.md`); canonical new commit/version/tag decision; stage-B source digest/re-pin verified offline, exactly one `links=vectoripc` library and feature-OFF exclusion; real Task agent MCP/AgentAccess live dispatcher A/B with same payload, FILETIME values and no replay; 300s four-channel Task cadence under CPU load; H5/H6 disable timing, installer proof and hosted UI CI. **No Task code, user process, vendor pin, public ABI, installed package or production default was changed to adopt this work.**
