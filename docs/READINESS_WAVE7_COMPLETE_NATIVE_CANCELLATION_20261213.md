# Wave 7 — Full Windows overlapped cancellation closure and Task-cadence evidence

**Status:** experimental, isolated native source only. **NOT MERGED / NOT ADOPTED BY TASK / NOT RELEASE-CERTIFIED.** 2026-12-13, source owner coordinator.

## Pinned provenance and implementation

Canonical source base `daf0d4f955b30fa6786181642caa036e3dc81b7d`, two detached Windows worktrees:
- Unmodified native baseline `/webstormprojects/vector-ipc-readiness-baseline`.
- Experimental variant `/webstormprojects/vector-ipc-readiness-poc`.

The Task repository's `task/crates/vectoripc-sys/vendor/src/platform/win/vipc_win_pipe.c` remains the original SHA-256 **`D387773A6FF510A866D5D4C3C1C768DE4E7B19B359C67A8D161664AEB4DEF1EE`**. Latest experimental native C source SHA-256 **`0ED3FB02DCE683BF9F645DAC5CA024A20A8AF57EC7A31D2773F8A17048D49727`**.

The event-driven readiness implementation prefetches exactly one native byte using overlapped `ReadFile`, waits on `OVERLAPPED.hEvent` instead of `Sleep(2)`, retains the byte privately across logically non-destructive `wait_readable` calls and drains it exactly once in `receive`. Single-reader lock, real kernel cancellation, 25ms settle and storage quarantine preserve pointer lifetime. Readiness failure codes distinguish successful cancellations, late peer close, access denial and `CANCEL_STUCK`.

### Additional Wave 7 fixes across other native cancellation surfaces

The helper `finish_pending_io`, previously unchanged from released v0.1.3, could return a misleading nominal `TIMEOUT` after unexpected `CancelIoEx` failure. The experimental helper now captures the original unexpected cancel error, **settles the kernel overlapped operation first**, then returns terminal `VIPC_ERR_IO/VIPC_PHASE_CANCEL`. If the settle succeeds, late `BROKEN_PIPE`, `ACCESS_DENIED` and other terminal kernel results map to their typed I/O status under the original `READ_HEADER`, `READ_PAYLOAD`, `WRITE_HEADER` or `WRITE_PAYLOAD` phase. A completed zero-byte **read** means peer closed, while a completed zero-byte **write** means `IO/ERROR_WRITE_FAULT`, matching normal `io_exact` semantics. A framed operation that expired is always **poisoned and never replayed**, including when late completion is successful.

The native `vipc_server_accept` also originally ignored both cancellation-call and final kernel-result errors after an accept deadline expired. The experimental listener now saves an unexpected `CancelIoEx` failure, completes the mandatory settle, resets the listener instance and returns terminal `IO/CANCEL` while poisoning it; a genuine canceled accept or late connection after the deadline returns `TIMEOUT/ACCEPT` with a clean new listener; settled `BROKEN_PIPE` or `ACCESS_DENIED` maps to the correct typed status/ACCEPT phase. Unsettled cancellation remains `CANCEL_STUCK`, poisoned/quarantined, not a recoverable timeout. This preserves the existing finite-timeout and destroy-not-racing contracts.

No exported C function, public structure, wire framing, named-pipe ACL, process privilege, ABI symbol, Task sampler or application transport switch changed. The semantic error outcome set expands, so the upstream **contract and version/tag** still require explicit ratification before any vendor upgrade.

## Deterministic genuine-kernel cancellation fault matrix

`tests/readiness_cancel_faults.c` is a dedicated Windows test translation unit that includes the native C file and uses **test-only** `WaitForSingleObject`, `CancelIoEx` and `GetOverlappedResult` replacements. The timeout is injected only once the actual target overlapped event is being waited on (real pending native read, blocked full-sized write or pending `ConnectNamedPipe`); this fixes an earlier flaky 1ms `GetTickCount64` deadline that sometimes expired before any I/O was pending.

Six injected outcomes are exercised for the three channel surfaces, and five for listener accept (**23 total**):

| Native surface | Cases | Asserts |
|---|---:|---|
| Readiness | 6 | no stale byte, recoverable NOT_FOUND, terminal cancel/peer/access errors, quarantine |
| Framed receive header | 6 | original operation phase, no partial payload, closed/no replay |
| Framed blocked payload send | 6 | genuine pending full-sized WriteFile, no ambiguous retry, closed |
| Listener accept | 5 | genuine pending ConnectNamedPipe, reset on recoverable timeout, correct terminal error and poison |

Outcomes are unexpected cancel failure, `ERROR_NOT_FOUND` race, unsettled cancellation, late `BROKEN_PIPE`, late `ACCESS_DENIED`, and a test-only **successful zero-byte completion** for readiness/receive/send. The zero-byte read must map to terminal `PEER_CLOSED` while a zero-byte full-payload write must map to terminal `IO/ERROR_WRITE_FAULT`. Each case injects exactly once into a **genuinely pending Win32 operation**, using a test-only event-wait timeout after the real kernel operation is pending. All **23/23 cases PASS**, and `ctest --repeat until-fail:100` **EXIT 0 across 100 whole-executable repetitions (2,300 injected outcomes)**. This test proves deterministic classification/ownership at the API boundary; simulated kernel return codes cannot demonstrate that the OS naturally produces each injected error in production. No production DLL/source hook is introduced.

Current experimental native source and tests: `npm test` **EXIT 0**, CTest **13/13 PASS**, installed-package C consumer **PASS**, installed-package C++ consumer **PASS**, incompatible v0.2 package correctly rejected. The current source additionally passed a four-channel×40×250ms smoke with exact post-idle frame verification; `git diff --check` **EXIT 0**.

## Task-cadence performance scope and provenance

A shared `benchmarks/readiness_slice_bench.c` (SHA-256 `46B02132B8F0A25FFF58E780F9DB4B53D0FF3CFC022A218ABB5E34EE18BE155F`) compiles against both the untouched same-HEAD baseline native C and the experimental C. It creates **four concurrent same-user native pipes** and tests 250ms readiness slices and exact post-idle correlated native frames. A shorter serial ABBA (A=original, B=event-prefetch) before the Wave7 framed-I/O/accept-only code changes showed mean process **209,822,088 raw active cycles A versus 26,502,399 B (≈7.92× less activity)** over 4×40 slices. **Raw CPU cycles are not durations or percentages**; GetProcessTimes CPU samples are coarse and variable. Original wake p50 7.992ms/p95 14.616ms vs event POC wake p50 0.023ms/p95 0.032ms came from a separately matched **native readiness-only** benchmark.

A five-minute **A47 experimental build** (before the Wave7 framed/accept error-classification-only changes) completed **4,800/4,800** concurrent readiness timeouts across four channels, all four exact post-idle frames correct; 312,031ms wall, process CPU **156.250ms / 0.05008% of one core**, below the 2% budget; mean 250ms wait ≈259.8–260.0ms, maximum observed **288.721ms**. The additional ~10ms deadline overshoot is real and matters for Task's H6 shutdown budget; no claim of perfect exact-250ms wake. A separate five-minute run of the **current Wave7 native source SHA `0ED3FB02…` ALSO PASSED**: **4,800/4,800** 250ms readiness timeouts, four post-idle exact frames, 312,547ms wall, `GetProcessTimes` CPU 156.250ms / **0.04999% of one core**, 2% budget PASS, raw process active cycles 827,962,086 (do not convert to time), mean wait ≈260.2–260.5ms and worst wait **306.457ms**. That run is source-matched to the latest framed/accept cancellation changes; the additional zero-byte test-only additions did not change native compiled C.

Neither the Task-style idle test nor standalone wake benchmark proves the user-facing Task app is faster than legacy transport. Real Task Monitor/AgentAccess same-workload B6, CPU allocation, process under load, WebView2 hosted UI and 300s true app idle remain independently gated.

## Required upstream promotion chain

Independent latest-source native-security audit → explicitly ratify expanded error matrix and D23 semantics → canonical upstream commit/version/tag decision → offline reproducible Stage B Task vendoring with checksum/one `links=vectoripc` proof → Task MCP/AgentAccess real cross-process feature-ON tests and default-OFF regression → same-operation legacy-vs-event-VIPC ABBA at p50/p95/p99, CPU/allocation and 300s under load → hosted UI/installer acceptance. Until then: **no Task vendor edit, no release/tag, no user process restart, no transport-default change**.
