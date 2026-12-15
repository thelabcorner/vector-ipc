# Wave 11 event-driven readiness: concurrent writer-poison stale handle hardening

Local isolated worktree: W:/Dev/vectoripc-w11-handle-safe, detached from candidate commit ed040a3863985b13ce25989210472b4cab96bea7. This worktree is NOT the validated candidate, the upstream canonical branch, or Task's vendor. There is no commit, tag, push, release, installer or production integration.

## Security finding addressed

The original event-driven readiness path captured a numeric Windows pipe HANDLE while a pending overlapped one-byte read waited on its event. A concurrent writer failure could poison and close the channel's HANDLE while the reader was waiting. After waking, the reader could call GetOverlappedResult or CancelIoEx on the revoked numeric value, potentially misclassifying an already-terminal channel if Windows reused the value.

This experimental patch adds read_wait_pipe_revoked and read_wait_revoked_result to src/platform/win/vipc_win_pipe.c. The implementation re-reads the atomic pipe pointer and poisoned flag before/after completion and around cancellation/settlement, maps a revoked channel to NOT_CONNECTED / WAIT_READABLE / ERROR_INVALID_HANDLE, and only clears read_pending after the kernel read-event actually signals. If the kernel has not settled, the pending flag remains set and the existing destroy quarantine prevents freeing kernel-owned OVERLAPPED/buffer state.

The change preserves the opaque wire framing, public C ABI, read_busy/write_busy arbitration, timeout semantics on healthy channels, and persistent-channel prefetch behavior. It does not add a dedicated wake-on-shutdown event; Task's 250ms slicing contract continues to apply.

Important residual: a concurrent close can theoretically occur between an atomic validation and a subsequent GetOverlappedResult or CancelIoEx call. Eliminating every such TOCTOU interval needs coordinated handle lifetime synchronization (or a proven reference/lock protocol) across writer abort and reader completion. This minimal patch lowers the observable stale-query window and gives deterministic terminal classification when poison precedes the guarded call; it is not a claim of full race freedom under arbitrary preemption.

## Native deterministic fault additions

tests/readiness_cancel_faults.c now injects a real poison_channel transition inside an overlapped readiness wait using test-translation-unit WinAPI shims. Two new cases force that revocation to occur immediately before (a) a WAIT_OBJECT_0 wake and (b) WAIT_TIMEOUT. They assert all of:
- read was actually pending when poison injected;
- immediate terminal NOT_CONNECTED / WAIT_READABLE / ERROR_INVALID_HANDLE;
- no GetOverlappedResult or CancelIoEx query with the revoked numeric handle during those paths;
- channel remains permanently closed; later wait cannot falsely return usable TIMEOUT;
- original full cancellation-fault matrix is preserved.

The code under test remains the real production C transport implementation compiled into the test TU; only test-local interception is synthetic. No new public API or production fault hook.

## Verification completed

- CMake VS2022 x64 Release with tests ON, benchmarks OFF, ExternalObject OFF and C++ facade OFF: configure exit0, compile modified native cancellation test exit0, MSVC strict warnings-as-errors as configured.
- Targeted ctest vectoripc_readiness_cancel_faults: 1/1 PASS, exit0.
- Full isolated CTest suite: 10/10 PASS, 0 failed, exit0, 17.42s.
- Full repository npm test (wrapper unit, full MSVC build/CTest, installed-package consumer smoke): EXIT0; package smoke C and C++ consumers pass, incompatible 0.2 package correctly rejected. No Illustrator process was involved.
- Repeated real native fault executable 25 runs: 25/25 PASS, both new poison-window branches executed each run.
- git diff --check exit0. Only source and tests are modified; isolated build-wave11 is untracked. This worktree remains detached/uncommitted.

Native source SHA-256 after patch: 0C8DFBB75CA82D5431972F4DF6DFB87F4723812C3D26F044E01D7B9413D987.
Fault test SHA-256 after patch: CBEAFB7AD1A06CAF0EFB8EF9562BD8F6A59FA8D2E9259F1EFF334FEA4710D9BC.

## Promotion gate

Have security/architecture independently assess remaining close-vs-guard TOCTOU and whether a shared/exclusive handle-lifetime protocol is required. If ratified, implement it in this research branch with deterministic interleaving and full CTest, and create a NEW source pin; do not silently mutate the previously benchmarked ed040a3 candidate. After official upstream version/ABI decision, a staged Task repin can be independently tested. No release yet.
