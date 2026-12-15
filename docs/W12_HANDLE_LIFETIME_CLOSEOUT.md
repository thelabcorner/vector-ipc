# Wave 12 — Native channel HANDLE lifetime closure

**Status:** independently source-reviewed, MSVC regression tested, and verified through isolated Task headless dispatcher. **EXPERIMENTAL, UNCOMMITTED; NOT an upstream release or production Task vendor.** December 14, 2026.

## Source identity and parent

- Local detached worktree: `W:\Dev\vectoripc-w11-handle-safe`, based on upstream candidate commit `ed040a3863985b13ce25989210472b4cab96bea7` (local version claim 0.1.4, not an official tag).
- Final native C source SHA-256: `05007D5BA7F4D7BFD5DE6BAF1A962394E1E6DB1057A4CEAA3D5049BFA6889A76`.
- Final native fault test SHA-256: `1C6361149F6D9D5EA330A4BE9E25CB02B08715A9A9A57E4AE6553EE9194B2E25`.
- Shipping Task v0.1.3 vendor C remains `D387773A6FF510A866D5D4C3C1C768DE4E7B19B359C67A8D161664AEB4DEF1EE`. The committed `ed040a3` candidate C remains `0ED3FB02…D49727` without this SRW lock. These are **three different source identities**; never attribute the patched proof to the earlier committed candidate or the shipping Task stack.

## Fix: exact pipe handle lifetime, not an optimistic atomic check

Before the fix, the event-driven readiness worker rechecked `channel->pipe` atomically before each kernel call but left a window for a writer to close that HANDLE and for Windows to recycle the numeric value between check and call.

The source now adds a private `SRWLOCK pipe_lifetime_lock` to every `vipc_channel`, initialized **before publication**. Each call on the shared HANDLE acquires an SRW shared lease, validates the expected handle identity and poison state **while holding it**, invokes exactly one native `ReadFile`, `WriteFile`, `PeekNamedPipe`, `CancelIoEx`, or `GetOverlappedResult`, captures `GetLastError` where applicable, and releases the lease. The writer/destroyer uses **exclusive** locking across `take_pipe_handle` + `DisconnectNamedPipe` / `CloseHandle`. This prevents a native handle close from interleaving the Windows system call.

The design deliberately **never holds** the SRW lock across `WaitForSingleObject` for overlapped completion, preserving Task's short 250 ms shutdown slicing and enabling an aborting writer to close the pipe while a reader waits. Revoked operations return terminal `NOT_CONNECTED` with the original read/write phase and no replay. A kernel-owned unsignaled OVERLAPPED still leaves its `read_pending` / `write_pending` flag set so destruction quarantines the tiny native allocation instead of freeing an in-flight kernel buffer.

## Deterministic adversarial regression coverage

The dedicated C test TU intercepts only test-local Windows calls; production code has **no fault injection hooks**:

1. Writer injects poison/close before an overlapped readiness wake; no stale completion query.
2. Writer injects poison/close before a readiness timeout; no stale cancellation query.
3. Reader manually holds a live shared lease, writer marks the channel poisoned and blocks exclusive close; the kernel HANDLE is demonstrably still valid until release.
4. More strongly, the test hooks **the real `GetOverlappedResult` call itself** while it holds the shared lease, starts a concurrent writer that attempts to close, verifies the HANDLE remains valid mid-call, and sees the writer complete immediately afterward.
5. All existing six-mode read/send/readiness and five-mode listener-accept cancellation/error-classification cases still pass.

Test execution from this detached worktree: MSVC Release native build exit0; CTest **10/10 PASS**; test executable **100 consecutive full passes**; repository `npm test` exit0 including installed C and C++ package-consumer smoke; `git diff --check` exit0. The four-channel 250ms native readiness cadence benchmark passed 160/160 timeouts and four exact post-idle frames, mean actual wait **260.804ms**, max **264.312ms**. Short-window Windows CPU-time reports were quantized at zero and do not establish zero CPU work.

## Independent source review

Independent security review `task/docs/coordination/vectoripc/security-review-wave12.md` concurs that the channel gate is complete for all channel `HANDLE` syscalls and that the source has no same-thread lock upgrade, long-wait lock hold or exposed use-after-close window. Independent native audit `task/docs/coordination/vectoripc/vipc-audit.md` §32 concurs on gate design, ABA safety and quarantine.

**Explicit residual:** the **server's** `listen_pipe` remains outside this per-*channel* gate. Its single-acceptor and destroy-not-racing-accept API contracts make it safe under supported usage; concurrent `vipc_server_destroy` racing a still-active accept is a caller contract violation, **and native quarantine does not prevent every pre-`accept_busy` use-after-free under that unsupported race**. Never describe this as concurrent-destroy-safe. To claim general server-handle concurrency safety either extend a separate server lifetime synchronization scheme or document the destroy-not-race precondition as an explicit contract/release condition. This is not silently classified as fixed.

## Isolated real Task integration

A separate non-shipping Task stage was generated by `task/scripts/stage-vectoripc-hardened-experiment.mjs` at `W:\Dev\task-vipc-014-WjIWAA`. It derives from a verified 0.1.4 candidate receipt but replaces only the **staged** native C, rewrites the staged SHA-256 manifest, records `task-vectoripc-isolated-hardening/1` and intentionally fails standard official-candidate promotion paths. `task/scripts/verify-vectoripc-hardened-stage.mjs` passed all ~27 digest/provenance checks while verifying unchanged shipping v0.1.3.

The isolated Task Rust fixture built offline and locked with `--features vectoripc,diagnostics`, and isolated MCP client built with `--features vectoripc`. Both passed, no production Task restart.

Real Task headless Monitor → AgentAccess → MCP independent-process ABBA×3 on the hardened stage, **600 live/normalized requests**, full conformance PASS:
- status p95 legacy 1.709ms vs hardened native 1.310ms (**23.35% improvement**).
- findProcesses25 p95 legacy 3.563ms vs hardened native 3.513ms (**1.41% improvement**).
Neither meets the proposed 30% native-vs-legacy adoption bar.

Independent frozen-data test uses Wave11's externally pinned four-operation deterministic Task snapshot (sequence 424242; 120 rows; exact 18-digit `creationTicks` identity). Initial test caught a benchmark argument typo (`inspectProcess` needs `expectedCreationTicks`, not `creationTicks`); corrected input without changing the oracle or product. Hardened stage then passed **360/360** requests (one ABBA cycle) and **1080/1080** requests (three ABBA cycles): exact structured-content SHA-256 matches externally pinned values on **all four** operations (status, findProcesses, inspectProcess, recentHistory), both transports, six blocks per mode. Result explicitly `crossTransportResponseEqualityVerified=true`, zero failures and no volatile-field normalization. Peer integration separately performed another 1080-sample hardened frozen ABBA and recorded `task/docs/coordination/vectoripc/wave12-hardened-frozen-abba.md`.

Caveat: this proves the **headless diagnostics frozen fixture**'s response equality, not a live WebView2 renderer or full real-time sampler history equivalence. The frozen p95 advantage for most operations remains below 30%; allocation/saturation and p99 release measurements remain open.

## Release promotion still blocked

This hardening remains **uncommitted**, so it is not ratified by an immutable upstream source commit or official 0.1.4 tag. No Task vendor was re-pinned. Remaining B1/B3/B4/B6/B7/B8 gates include upstream contract/version approval, separate listen-pipe contract documentation, official source commit & tag, Task Stage B checksum/installer, release-quality performance/CPU/memory/alloc under contention and quiet-window 300s app-level session proof, hosted Task UI test and CI. The user's production transport stays legacy by default, native feature OFF.

No release-certified claim follows from a successful isolated experimental test.
