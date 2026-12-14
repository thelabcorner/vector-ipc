# VectorIPC v0.1.4 Wave 15 — bounded overlapped staging and release gates

**2026-12-14 | Experimental/uncommitted candidate — NOT RELEASE CERTIFIED.**

## Source/provenance

- Base candidate commit: `ed040a3863985b13ce25989210472b4cab96bea7` (0.1.4 candidate, not an official upstream 0.1.4 release).
- Windows C source: `src/platform/win/vipc_win_pipe.c`, SHA256 `19587dff6f65071b5ed47595603450f2dfab8ae2611a4a942984bc2a34e5d88a`.
- Fault-test source: `tests/readiness_cancel_faults.c`, SHA256 `f572528bc49986109012cf08fa888ed335883c9903d27fdcf6949805f95cdeda`.
- Task's **separately staged** W15 candidate: `W:\Dev\task-vipc-014-tPwDgm`, with `candidate-stage.json` `hardeningKind=W15_BOUNDED_GEOMETRIC_STAGING_PREFLIGHT_OOM`. 29/29 source/vendor/input integrity checks passed.
- Task's shipping native vendor remains v0.1.3, C hash `d387773a6ff510a866d5d4c3c1c768de4e7b19b359c67a8d161664aeb4def1ee`. The isolated W15 stage must NEVER silently be promoted.
- Upstream integration worktree `W:\Dev\vectoripc-w15-release-integration` is a separate branch based on the current upstream `origin/main` merge of Python/.NET/JS/Node-API SDK previews; it cherry-picks the event-readiness candidate before applying Wave11–15 hardening. All Python/.NET/JS and Rust SDK source previews remain deliberately **pinned to native v0.1.3** until a separately reviewed v0.1.4 SDK promotion. Do not rewrite their vendored manifests merely because the root native implementation has advanced.

## Win32 model and correctness invariants

The Windows APIs can retain an overlapped operation after a cancellation request returns, including after a deadline. Microsoft documents that an overlapped source/destination and OVERLAPPED allocation must remain valid until completion: [ReadFile](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-readfile), [CancelIoEx](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelioex), [Windows asynchronous I/O](https://learn.microsoft.com/en-us/windows/win32/fileio/synchronous-and-asynchronous-i-o).

1. All framed overlapped kernel reads/writes operate on **channel-owned** read and write buffers plus channel-owned completion DWORDs. Never pass caller stack, Rust-borrowed payload, temporary frame header, or drain-buffer storage to an operation that may outlive the synchronous call.
2. Each direction stages at most `VIPC_IO_STAGE_CHUNK_BYTES = 256 KiB`, with geometric growth from 64 bytes, reallocating only after the preceding operation has settled; high-water stage storage is at most **512 KiB per channel** even for legal 16 MiB messages. `io_exact` transmits/receives chunks sequentially on the same deadline, with no extra wire headers.
3. Send pre-reserves the maximum staging capacity needed for its payload (or header) **before writing the header**. A failed `HeapAlloc`/`HeapReAlloc` causes `OUT_OF_MEMORY` without sending any header or poisoning the channel; an actual failed/partial send remains terminal, never replayable.
4. Reader/writer busy ownership is claimed **before** the post-CAS open-state check; a delayed same-direction call cannot overwrite an unsettled `OVERLAPPED`, event, or `read_pending`/`write_pending` quarantine. Channel pipe syscalls use a short shared SRW lock; pipe close/take uses the exclusive lock. Waits never hold that lock.
5. Catastrophic unsettled cancellation intentionally quarantines the channel with its native staging, completion counters, events and OVERLAPPEDs. A normal settled destroy frees these buffers. This retains bounded memory instead of risking a kernel UAF; there is no asynchronous reaper yet.
6. `vipc_server_destroy` concurrent with `vipc_server_accept` remains an **unsupported caller contract violation**. The listener pipe has no channel-style shared/exclusive lifetime gate. The W12 doc's prior blanket quarantine/UAF claim has been corrected.

## Tests performed

- MSVC native C/C++/ExternalObject packaging: `npm test` **passed 13/13 CTest cases** and package-install consumer smoke tests.
- Isolated native cancellation test TU: `ctest --test-dir build-wave11 -C Release -R '^vectoripc_readiness_cancel_faults$' --output-on-failure` passed after additional OOM, multi-chunk, stable completion-DWORD pointer and zero-extra-realloc warm-path assertions.
- `git diff --check` passed.
- Task stage B3 verifier: 29/29, source pinned, shipping vendor unchanged; both Task real fixture and MCP `cargo build --offline --locked` compiled.
- Frozen Task Monitor/AgentAccess/MCP ABBA ×3: **48/48 blocks, 1,080/1,080 exact response digests, zero typed errors, no volatility normalization**, all four workloads. Independent frozen oracle unchanged.
- Post-patch negative verifier tests validate phase-source identity, reject missing phase stamps, altered digests, bad byte accounting, invalid 300-second assertions and mismatched stage receipts.
- Native static analysis/ASan/saturation/hosted E2E and application packaged installer remain independent gates. Do not describe a green unit-test matrix as full production certification.

## W15 debug/headless ABBA p95

| RPC | Legacy p95 µs | W15 VectorIPC p95 µs | Improvement |
|---|---:|---:|---:|
| status | 1876.4 | 1410.3 | 24.84% |
| findProcesses proc-01 | 3007.85 | 2450.1 | 18.54% |
| inspectProcess pid5119 | 1999.0 | 1752.1 | 12.35% |
| recentHistory limit1 | 2909.3 | 2163.2 | 25.65% |

Source evidence in Task: `docs/coordination/vectoripc/wave15-bounded-abba-contract.json` (SHA256 `e90dac1231443b7b60e4e37272ae8deb4af6e524c6fe947f8f598352a2c93ea3`) and `wave15-bounded-abba-result.json` (SHA256 `af82113bfaa758c1d9790b84919dc0368d81fa87d55b90e4cac69063c2f1d270`).

**All four fail the proposed >=30% p95 gate.** These are debug/headless process tests under non-isolated machine load, not release-grade tail guarantees. The W13 instrumented profiling showed much of the round-trip time outside native client phases; do not chase isolated native lock microseconds to mask RPC/stdio overhead.

## Release blockers — all independently enforced

- B1: upstream reviewed, committed, immutable 0.1.4 source + tag (including this W15 hash) and ABI/contract ratification.
- B3: official Task vendor re-pin from that tag, lockfile/source manifest verification, reproducible release binaries and installer executable audit.
- B4/H5/H6: supported source-bound saturated 4-client workload, shutdown deadlines, crash/recovery and generation-fence verification under load.
- B6: at least 30% p95 improvement on all accepted workloads, plus production p99/CPU/allocations/large-payload throughput; authentic >=300s W15 sessions and resource bounds.
- B7: actual shipped Task Tauri/WebView + MCP end-to-end tests (not diagnostics fixture).
- B8: Windows hosted CI matrix and packaging acceptance on the exact immutable release source. Candidate PR workflow `.github/workflows/native-014-qualification.yml` executes MSVC Release native/package tests, static analysis, AddressSanitizer and stress/soak on Windows 2022. The workflow must actually execute on a pushed commit and report green before any hosted-test claim; defining YAML alone is not evidence. Existing separate Python/.NET/Node-API/Rust SDK CI remains independently pinned to v0.1.3.

**Verdict: NO SHIPPING PROMOTION until gates close.** Debug/headless correctness and sustained-session proof are not the same as release certification.
