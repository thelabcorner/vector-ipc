# VectorIPC Windows event-driven readiness — isolated experimental prototype

Date: 2026-12-13. **EXPERIMENTAL; NOT MERGED, VENDORED OR RELEASED.** Source base from detached Git HEAD daf0d4f955b30fa6786181642caa036e3dc81b7d. Owner lane coordinator; main VectorIPC and Task pinned vendor left untouched.

## Hypothesis and confirmed bottleneck

Canonical VectorIPC v0.1.3 Windows `vipc_channel_wait_readable` uses `PeekNamedPipe` followed by `Sleep(2)` polling. The native source itself says nominal 2 ms is effectively a Windows timer tick (~15.625 ms), previously qualified at median 6.7–8.2 ms and p95 14.1–15.0 ms. Task's real Monitor+AgentAccess B6 smoke showed ~30.4ms per native request with a second async client 1ms-sleep reply poll; replacing the client reply poll with Tokio oneshot reduced that to ~15.1ms but still exceeded the ~0.7ms legacy control. This prototype isolates the remaining native wait cost; it is **not yet Task product throughput evidence**.

Two detached worktrees from the SAME HEAD: `../vector-ipc-readiness-baseline` unmodified original C transport; `../vector-ipc-readiness-poc` experimental new transport. No Task source/vendor/version/ABI/public header changes.

## Implementation details

Edited `src/platform/win/vipc_win_pipe.c` in the POC worktree only:
- A channel-owned, stable one-byte `prefetched_byte` plus `prefetched_valid` slot. Existing `read_busy` single-reader synchronization protects it.
- If `PeekNamedPipe` sees bytes already buffered, existing fastpath returns readable immediately. If empty, issue a **real overlapped 1-byte `ReadFile`** using the channel's owned `read_overlapped` and `read_event`, and block on `WaitForSingleObject(event, remaining_deadline)`, not `Sleep(2)`.
- On successful read, preserve that byte privately. `io_exact(is_read)` drains the prefetched byte first exactly once and then reads remaining native frame bytes. This is *logically* non-destructive for callers; the raw kernel pipe consumed one byte but the public frame stream is unchanged.
- On readiness timeout, `CancelIoEx(pipe, &read_overlapped)`, wait the canonical 25ms cancel settle, and inspect `GetOverlappedResult`. If completion won the cancel race with one byte, retain that byte in the slot **even when this call returns TIMEOUT**. The next wait or receive sees it, rather than losing/replaying it. **Independent architecture review caught a fail-closed defect** in the initial POC SHA `D8BB...`: an unexpected `CancelIoEx` failure (other than `ERROR_NOT_FOUND`) could set `poisoned` yet still return nominal TIMEOUT. This is FIXED in current source: an unexpected cancel error is saved, overlapped completion is settled first, then `VIPC_ERR_IO` with `VIPC_PHASE_CANCEL` is returned (the outer listener poisons the channel). Only true bounded cancel success can return a reusable TIMEOUT. A fresh final `npm test` after this fix passed.
- If cancellation remains outstanding, preserve `read_pending`, set poison and abort handle; native destructor quarantines still-kernel-owned OVERLAPPED storage/buffer instead of use-after-free. Distinct peer-close/native error phases remain `VIPC_PHASE_WAIT_READABLE`.
- No new thread, timer-resolution mutation, global state, DACL change, privilege or API symbol. Existing writer's simultaneous overlapped operation is untouched.
- Test harness only: `benchmarks/readiness_idle_bench.c` fixes argc >5 to >6 (five optional CLI arguments plus program name) and `tests/readiness_stress.c` adds repeated wait0/nonduplicate checks, bounded stopwatch scheduling tolerance for peer-close (initiation occurs before stopwatch), and 192-frame timeout/delivery adversarial exercise.

Official API contract underpinning review: Microsoft's `CancelIoEx` documentation says cancel requests may complete normally and cancellation does **not wait** for completion; the `ReadFile` and asynchronous I/O documentation requires both OVERLAPPED storage **and destination buffer** remain valid until completion; `GetOverlappedResult` determines final result. The 25ms settle/quarantine disposition is the existing canonical VectorIPC safety strategy. References: https://learn.microsoft.com/en-us/windows/win32/fileio/cancelioex-func ; https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-readfile ; https://learn.microsoft.com/en-us/windows/win32/fileio/synchronous-and-asynchronous-i-o .

## Actual matched A/B measurement

Both from identical HEAD, same Windows 11 workstation, MSVC 19.44, same `npm run bench:idle` harness with **2,000ms idle interval ×3 samples, 120ms send-spread and 121 wake events**, default 2%-one-core idle budget:

| Metric | Baseline: Peek + Sleep(2) | POC: native event + prefetch |
|---|---:|---:|
| Wake minimum | 0.351 ms | 0.014 ms |
| Wake median | 7.992 ms | **0.023 ms** |
| Wake p95 | 14.616 ms | **0.032 ms** |
| Wake maximum | 15.744 ms | **0.067 ms** |
| Matching frames | 121/121 | 121/121 |
| Six-second idle CPU budget | PASS | PASS |

Ratio: ~347.5× lower wake median, ~456.8× lower p95. These are *readiness notification* measurements. They do NOT certify equal-workload Task throughput/CPU allocation or show a 300× application speedup. Six-second CPU reads quantized to 0ms on the test host, so no false “zero cost” absolute claim.

## Validation and adversarial behavior

- **Latest current-source MSVC19.44 Release `npm test`: EXIT 0, CTest 13/13 PASS** (includes new dedicated Win32 `CancelIoEx` + `GetOverlappedResult` fault injection tests), installed C and C++ package consumer smoke PASS, v0.2 incompatible package properly rejected. Earlier 12/12 runs preceded the added fifth-error-class test executable and are superseded for final-source certification. Fault-injection CTest was repeated **100 consecutive passes**, `ctest --repeat until-fail:100`, EXIT 0.
- CTest readiness_stress rerun after repeated-zero-timeout additions: PASS. First rerun exposed preexisting peer-close assertion scheduling race (peer close delay started before stopwatch, 141ms measured vs >=150 strict expectation); test now permits 50ms initiation tolerance **without changing** required status=PEER_CLOSED, phase WAIT_READABLE, accepted native pipe platform codes, 1s upper bound, closed channel and no later valid receive. Subsequent CTest readiness_stress PASS.
- Extended `readiness_stress.c`: same persistent channel, 192 exact native frames with unique correlation+payload. **64 pre-send timeout/cancel cases, 38 live pending-send timeout/cancel cases and 154 immediate-ready cases**, using a test-only 25ms peer-delay on selected rounds to force delayed completions and bounded cancellation. Each followed by repeated zero-timeout wait and exactly one receive; no duplicated/lost/reordered bytes. `vectoripc_readiness_stress.exe 25 15 2 150` EXIT 0 with the above counters, peer-close 156ms and abrupt peer exit235ms.
- **Completed 300-second native idle qualification** (`npm run bench:idle -- 60000 5 120 120 2.0`, exit 0). All **5/5** 60-second waits returned exactly `VIPC_ERR_TIMEOUT`, phase `wait-readable`, channel remained open. Observed wait median **60,007.580 ms**, max **60,013.895 ms** (max deadline deviation **13.895 ms**). CPU budget **2% one core PASS**; measured waiter/process CPU across five waits printed 0ms at this host's CPU counter resolution, so NOT an assertion that real CPU work is literally zero. An additional **300.1-second blocked control** measured process CPU **78.125ms (0.0260% of one core)**. Following the long idle, **121/121** frames correct, wake p50 **0.025 ms**, p95 **0.048 ms**, max **0.497 ms**. The 300s test uses a synthetic peer/native primitive only, not Task's actual production UI, sampler, 300s B6 parity or CPU-saturation p99. Latest amended 192-frame send-delay stress is separately measured as described above; final `npm test` after all changes EXIT 0 with 13/13 native CTest including native cancellation fault injection and installed-package consumers PASS. This 300s figure predates the final late-settlement error-classification fix, and must not be attributed as re-run on final A47 source.

## Further final-source corrections and adoption evidence

The initial native timeout logic could misclassify **late `GetOverlappedResult` terminal errors** as a benign timeout after the kernel read event settled. Final A47 source handles `ERROR_OPERATION_ABORTED` as a reusable timeout only, while mapping late `ERROR_BROKEN_PIPE` to terminal `VIPC_ERR_PEER_CLOSED`, late `ERROR_ACCESS_DENIED` to `VIPC_ERR_ACCESS_DENIED`, and any other unexpected terminal I/O failure to its mapped error with `VIPC_PHASE_WAIT_READABLE`. Five deterministic Win32 fault modes have executable coverage and passed 100 serial repeats. The status matrix and API versioning implications are in `docs/READINESS_EVENT_CONTRACT_DRAFT.md`. Measured four-channel cancellation cadence, CPU cycle ABBA and 60s/wait overshoot are in `docs/READINESS_SLICE_AND_CANCEL_EVIDENCE_2026-12-13.md`.

## Source evidence anchors

- **Current experimental native source SHA-256: `A47B7BF1992FD75A4ED134E741A0D876D7E3FF16A4DF08650A1713400BD4C13F`** (supersedes BF5 after late terminal peer-close/access-denial settlement fix) (`src/platform/win/vipc_win_pipe.c`).
- Adversarial native test SHA-256: `1D378E54F05D98B9E211069A18CC3B2894E9086F9688BA7BAE99B27D3EF7F7CF` (`tests/readiness_stress.c`).
- Benchmark harness argument correction SHA-256: `58D6D4D886E9A9C2A1CE81026B9694F6F2DF31C78816B5449D5ABE9D4421E610` (`benchmarks/readiness_idle_bench.c`).
- Task pinned native C source SHA-256 remains `D387773A6FF510A866D5D4C3C1C768DE4E7B19B359C67A8D161664AEB4DEF1EE`, distinct from experimental SHA. All work exists only in detached worktree `vector-ipc-readiness-poc` from HEAD `daf0d4f`; original VectorIPC main tree and Task pinned `vectoripc-sys/vendor` were not changed by this experiment. The architecture lane independently ratified the **research-only** artifact, not a Task vendor/tag/default adoption. No commit, tag, release or vendor pin modification.

## Outstanding independent gates and limitations

1. Independently audit native cancel races on real Windows builds and kernel handle ownership, especially `CancelIoEx` returning ERROR_NOT_FOUND, 25ms settle, abandoned I/O quarantine, and close while a prefetched byte is pending. No source copying to Task vendor until this review and repeat CTest.
2. A 300-second single-readiness-slice idle experiment on the previous BF5 behavior, 192-frame adversarial cancellation stress, and full current A47 `npm test` suite (13/13 plus installed-package checks) pass on the isolated experimental worktree. The new `benchmarks/readiness_slice_bench.c` reproduces **four simultaneous channels ×250ms slices** on current A47, with 960/960 timeouts and post-idle frame validation on both baseline and variant. The matched short ABBA measured ~7.92× fewer process CPU cycles (RAW cycles only, not CPU time) with the event-driven variant; see `docs/READINESS_SLICE_AND_CANCEL_EVIDENCE_2026-12-13.md`. Repeat under CPU saturation and independent Windows timer-resolution states; independently audit CPU counter quantization and the kernel cancel settle/quarantine path. These are not Task's qualified 300-second B6 true-application workload.
3. Rebuild immutable canonical C source SHA/version and vendor provenance **only after explicit version/pin architecture decision**. A changed vendor file without updated manifest invalidates Task's reproducible checksum. This is a new internal implementation, no public wire/FFI change.
4. B6 actual Task real Monitor/AgentAccess legacy per-call vs native persistent ABBA, response normalization/provenance, CPU/allocation and qualifying 300s idle, after both client oneshot and native event-ready optimizations. The existing real B6 client-only A/B shows ~30ms → ~15ms native, still ~0.7ms legacy.
5. Maintain legacy default, VectorIPC Cargo feature default OFF and independent security/architecture/acceptance; NO RELEASE.
