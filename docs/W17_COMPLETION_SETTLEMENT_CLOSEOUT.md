# VectorIPC 0.1.4 Wave 17 — pending completion and readiness settlement

**2026-12-14. Experimental release candidate, no official upstream tag and no Task shipping repin.**

## Source identities

The preceding W16 commit `940d7ce8c8487c655b66c8a504c85206a5802814` fixed framed synchronous/pending completion counts and the pre-header read allocation OOM. An independent read-only static source review discovered additional completion count paths in readiness and cancellation settlement. W17 directly fixes those defects. It does not alter the public C ABI, wire framing, endpoint name grammar, access control, or 16 MiB wire cap.

Exact Wave 17 source SHA256:
- Windows native `src/platform/win/vipc_win_pipe.c`: `f4bbbfe1682c7d6dd8ad4422aa9ef7568b15073e7968e2626ff038aa8867ce5a`.
- Adversarial native fault-test `tests/readiness_cancel_faults.c`: `c747e4dbd2189e64fefdc40c617be7554e5a27cf1fbe786e4920e1dc1b1cfe1d`.

## Correctness changes

- **Readiness synchronous prefetch**: an impossible `ReadFile(..., length=1)` success with reported `done > 1` now returns `VIPC_ERR_IO`, `ERROR_INVALID_DATA`, phase `VIPC_PHASE_WAIT_READABLE`, poisoning the channel (not `PEER_CLOSED`).
- **Readiness event completion**: a signalled `GetOverlappedResult` reporting `done > 1` has the same terminal classification.
- **Readiness timeout/cancel-settled completion**: after a real pending `ReadFile` and `CancelIoEx` settlement, `done > 1` is rejected before the one-byte prefetch status and any reusable `TIMEOUT` classification. This directly closes the source-reviewed high-severity fail-open classification gap; no future attempt can reuse an untrusted channel.
- **Framed timeout settlement**: `finish_pending_io()` receives the exact requested segment length, and `GetOverlappedResult` success with a count greater than that segment is rejected as terminal `IO/INVALID_DATA` under the original read/write phase. The channel remains poisoned, as required for any ambiguous framed timeout; error provenance is no longer disguised as benign `TIMEOUT`.
- **Receive preflight after existing prefetch**: when `wait_readable()` already holds the first header byte in channel-owned `prefetched_byte`, a subsequent `receive()` header-stage allocation OOM leaves `prefetched_valid` set and `read_busy` released; a retry reassembles the exact original header and payload once.

## Deterministic native regression tests

The test-local `CancelIoEx` and `GetOverlappedResult` shims now inject impossible successful `done = 2` and `done = UINT32_MAX` **after true pending Windows pipe operations**, verifying readiness and framed read/write post-timeout completion reporting. They check phase, native error code, non-reusable channel, no partial output and no lost kernel-owned lifetime state. A concurrent prefetch/OOM test waits until an actual pending one-byte overlapped read, then sends a frame, proves the prefetch was acquired, rejects a forced header allocation, and validates exact replay after retry. Existing tests cover W15's bounded channel-owned 256KiB staging and W16's regular framed counts, zero-extra-realloc steady state, and payload-stage OOM poison.

The first introduced prefetch/OOM test failed because sending a frame **before** `wait_readable()` caused the deliberate test precondition (pending prefetch) to be false; the fixture was corrected to wait on a real pending one-byte `ReadFile` in a separate worker before sending. After correction the targeted native fault executable passed. There is no production behavior change associated with that initial test mistake.

## Release qualification and boundaries

Source-specific native `npm test`, MSVC `/analyze`, MSVC AddressSanitizer and long stress are required again for this W17 hash. **The candidate is not certified merely because the preceding W16 SHA passed CI.** GitHub PR #4 [Windows hardening candidate](https://github.com/thelabcorner/vector-ipc/pull/4) must pass hosted workflows on the final W17 commit. Task must independently build and test W17 in a new isolated source-pinned stage (not reuse the W16 300s file), with frozen MCP parity, live status/conformance, robust 300s auth session, crash/H5/H6 and packaged Tauri/WebView2 tests. Per-operation `>=30%` p95 acceptance has not passed consistently; p99, CPU, allocations and performance under contention also remain open.

**The shipping Task vendor, native v0.1.3 SDK previews and legacy default are unchanged.**
