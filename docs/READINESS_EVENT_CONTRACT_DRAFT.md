# Proposed VectorIPC event-readiness contract — experimental revision

**Status:** draft for upstream API and version review only, dated 2026-12-13. This document describes the isolated `vector-ipc-readiness-poc` implementation. It does **not** revise the released `v0.1.3` public API, the Task vendor checksum, or the default Task transport.

## Behavior and ownership

`vipc_channel_wait_readable(channel, timeout_ms, error)` is still one reader-side operation. One send may proceed concurrently, but another receive or wait must fail immediately with `VIPC_ERR_BUSY`. The function is **logically non-destructive**: callers must see the same bytes, order, and length from a subsequent framed `receive` as if readiness had never been called. Unlike the released implementation, the new implementation is permitted to consume *one native pipe byte internally* and cache it in the channel-owned `prefetched_byte` slot. This slot is private, lives alongside `read_overlapped` in the native channel object, and may be consumed **exactly once** by the next framed receive. The slot must never be exposed in public ABI structures or cleared by an unrelated writer.

A successful `wait_readable` must not require the caller to wait a Windows scheduler tick. Already-buffered bytes and a previously prefetched byte return immediately. For `timeout_ms=0`, an empty channel returns `VIPC_ERR_TIMEOUT` without starting a new overlapped read. Repeated wait calls before receive leave a cached byte readable, including zero-timeout calls. After a frame has been received, a new zero-timeout call on an empty channel returns `VIPC_ERR_TIMEOUT`.

The caller's finite `timeout_ms` bounds the wait on the readiness event, **not necessarily return time**. A timed-out overlapped operation must be cancelled and settled before the channel-owned `OVERLAPPED` storage and the one-byte destination can be reused or freed. This implementation permits the existing **25 ms cancellation settle allowance** (plus platform scheduling granularity) beyond the nominal wait. The channel must not be destroyed while an I/O operation is in progress; if cancellation cannot settle, it becomes terminal and the native channel allocation is quarantined according to existing VectorIPC lifetime rules.

## Explicit status/phase matrix

| Event | Required result | Phase | Channel |
|---|---|---|---|
| Already buffered or native read completes with one byte | `VIPC_OK` | `NONE` | Open; cached byte retained |
| Deadline expires and cancellation settles with `ERROR_OPERATION_ABORTED` | `VIPC_ERR_TIMEOUT` | `WAIT_READABLE` | Open, stream synchronized |
| Cancellation races with successful one-byte read | `VIPC_ERR_TIMEOUT` at expired deadline | `WAIT_READABLE` | Open, byte privately cached for next call |
| Cancel returns `ERROR_NOT_FOUND` because request already completed | Classified by final `GetOverlappedResult` | As below | Depends on final status |
| Completed read/settle reports `ERROR_BROKEN_PIPE`, `ERROR_PIPE_NOT_CONNECTED`, or `ERROR_NO_DATA` | `VIPC_ERR_PEER_CLOSED` | `WAIT_READABLE` | Closed, poisoned |
| Completed read/settle reports `ERROR_ACCESS_DENIED` | `VIPC_ERR_ACCESS_DENIED` | `WAIT_READABLE` | Closed, poisoned |
| Completed read/settle reports another non-cancellation I/O error | `VIPC_ERR_IO` | `WAIT_READABLE` | Closed, poisoned |
| `CancelIoEx` itself fails with error other than `ERROR_NOT_FOUND`, but settlement completes | `VIPC_ERR_IO` | `CANCEL` | Closed, poisoned |
| Cancellation does not settle within 25 ms | `VIPC_ERR_CANCEL_STUCK` | `CANCEL` | Closed; kernel-owned storage quarantined |
| Second concurrent reader | `VIPC_ERR_BUSY` | `WAIT_READABLE` | Unchanged |
| Channel already closed | `VIPC_ERR_NOT_CONNECTED` | `WAIT_READABLE` | Closed |

The status values are **existing ABI v1 enum variants**. Their new reachability from the readiness wait still constitutes a *semantic contract expansion*: previously a normal `wait_readable` timeout could not reach the cancellation failure/quarantine path. Upstream documentation and a version/tag decision are required even though headers, exported symbols, wire framing and type layouts remain compatible.

## Error race linearization

The implementation's linearization points are the `GetOverlappedResult` completion and the already-held reader-slot lock. If a deadline and a peer closure race, the definitive kernel result wins over nominal timeout. A settled `ERROR_OPERATION_ABORTED` is a reusable timeout; a settled `ERROR_BROKEN_PIPE` is a *terminal peer closure*, never a reusable timeout. An unexpected native `CancelIoEx` failure must never return a benign timeout on a poisoned channel. Any success at the cancellation boundary still owns its one-byte buffer until the next receive or channel destruction.

No global timer-resolution changes (`timeBeginPeriod`), polling threads, elevation changes, new Win32 privileges, named-pipe ACL changes, remote connections, application authentication changes, native sampler changes or hidden Task fallback/retries are allowed.

## Task-specific integration gate (not yet approved)

Task currently uses **250 ms readiness slices** on up to four engaged channels, NOT one 60-second wait. Therefore bench evidence must include *four concurrent native channels ×250 ms slices*, both idle CPU and deadline overshoot, and the post-idle ability to receive exact framed content. A five-minute single-readiness-wait CPU sample alone does not certify Task's cancel/restart cadence. Keep Task's current pinned vendor `v0.1.3` and feature-OFF legacy default until an upstream canonical version decision and source re-pin with verified manifest hash, independent security review, identical Task real-dispatcher legacy/VectorIPC ABBA, fault tests, 300s Task idle, CPU/allocator envelope and hosted UI CI. No broad file copying, host restart or release tag.

## Executable evidence in the detached worktree

- `tests/readiness_cancel_faults.c`: test-translation-unit-only Win32 `CancelIoEx` and `GetOverlappedResult` fault shims; expected `CANCEL`/IO, `NOT_FOUND`/reusable timeout, stuck cancel/quarantine, late `BROKEN_PIPE`/peer closure, late `ACCESS_DENIED`/access denial. **Five fault modes passed in a focused test**; no hook is present in the compiled production transport.
- `tests/readiness_stress.c`: 192 exact frames across 64 forced pre-send and 38 delayed in-flight cancellation timeouts, plus repeated zero-timeout readiness and peer-close/abrupt-exit tests.
- `benchmarks/readiness_slice_bench.c`: matched four-channel/250ms workload built against untouched same-HEAD baseline and event POC, with process+worker CPU, deadline overshoot and post-idle exact-frame verification. Short 40-slice tests passed on both variants, with a 2% one-core ceiling.
- `benchmarks/readiness_idle_bench.c`: separate 300s native idle qualification, 5×60s, 121 post-idle events. This is **a different cadence** from Task and must be labeled accordingly.

No result in this document implies release approval or a Task-level speedup.

## Framed I/O and listener cancellation classification

The same Windows overlapped cancellation rule applies to the private
`finish_pending_io` helper that is shared by framed `send` and
`receive`. This is a **separate** terminal operation from non-destructive
readiness. Once a framed I/O operation has passed a kernel byte boundary and
its deadline is exhausted, its delivery is ambiguous and the channel **must
always be poisoned**, even if the late kernel completion indicates success.
The caller must **never retry** the original message on that channel.

| Framed deadline/cancel outcome | Public status | Phase | Subsequent channel |
|---|---|---|---|
| Cancellation completes with `ERROR_OPERATION_ABORTED` | `VIPC_ERR_TIMEOUT` | Original `READ_HEADER`, `READ_PAYLOAD`, `WRITE_HEADER` or `WRITE_PAYLOAD` | Closed |
| A successful read settles with zero bytes | `VIPC_ERR_PEER_CLOSED` | Original read phase | Closed |
| A successful write settles with zero bytes | `VIPC_ERR_IO`, platform `ERROR_WRITE_FAULT` | Original write phase | Closed |
| Settlement reports `ERROR_BROKEN_PIPE` | `VIPC_ERR_PEER_CLOSED` | Original I/O phase | Closed |
| Settlement reports `ERROR_ACCESS_DENIED` | `VIPC_ERR_ACCESS_DENIED` | Original I/O phase | Closed |
| `CancelIoEx` returns an error other than `ERROR_NOT_FOUND`, and the operation settles | `VIPC_ERR_IO`, original cancellation error preserved | `CANCEL` | Closed |
| Cancellation does not settle within 25 ms | `VIPC_ERR_CANCEL_STUCK` | `CANCEL` | Closed; pending memory quarantined |
| A complete payload crosses the native pipe after the caller's deadline | `VIPC_ERR_TIMEOUT` (ambiguously delivered) | Original I/O phase | Closed; no replay |

The listener's `vipc_server_accept` has an independent, single-acceptor
cancellation boundary. Its timed-out pending `ConnectNamedPipe` is
`CancelIoEx`-cancelled, its kernel event is settled and the listener instance
is reset before reporting any recoverable timeout or mapped native peer error.
A successfully completed accept *after* the caller's deadline is intentionally
not returned as a new channel; the instance is reset rather than emitting a
stale connection.

| Accept deadline/cancel outcome | Public result | Phase | Listener |
|---|---|---|---|
| Settled `ERROR_OPERATION_ABORTED` or late connection after expired deadline | `VIPC_ERR_TIMEOUT` | `ACCEPT` | New listen instance usable |
| `CancelIoEx` reports `ERROR_NOT_FOUND` (already complete) | Determined by final `GetOverlappedResult` | As outcome | Reset or terminal |
| Settled broken-pipe / access-denied / other native error | Existing `map_io_error` status | `ACCEPT` | New instance, unless reset failed |
| Unexpected `CancelIoEx` error other than `ERROR_NOT_FOUND`, after settle | `VIPC_ERR_IO` with original Windows code | `CANCEL` | Poisoned |
| Unsettled cancellation past the 25 ms bounded settle | `VIPC_ERR_CANCEL_STUCK` | `CANCEL` | Poisoned; memory quarantined |

A failed listener reset is never concealed by a previous timeout: it returns
the reset failure with its exact native phase/status and poisons the listener.
Both channel and listener destructor contracts still prohibit destruction
racing an in-flight operation.

### Executable, fault-injected evidence

`tests/readiness_cancel_faults.c` compiles the real Windows native
transport in a **dedicated test translation unit** and overrides
`WaitForSingleObject`, `CancelIoEx`, and `GetOverlappedResult` only
within that unit. The controlled timeout fires only *after* a real overlapped
read/write/accept is pending, eliminating the nondeterminism from earlier
one-millisecond wall-clock tests.

The final matrix exercises six settlement scenarios each for non-destructive
readiness, framed header receive and full-sized blocked payload send, and five
for pending listener accept. The additional channel scenario injects a
successful zero-byte completion. The 23-case executable passes 100 consecutive
runs without adding any override hooks to the actual
production static library. See
`docs/READINESS_SLICE_AND_CANCEL_EVIDENCE_2026-12-13.md` for source
hashes and quantitative benchmarking.

**Version posture:** this section is a draft for an upstream semantic
revision only. Existing ABI status enum numeric assignments, wire messages,
headers, named-pipe DACL, peer identity, and exported symbols remain
unchanged. The broadened error reachability must nevertheless be documented,
independently reviewed, versioned and included in an upstream canonical
commit before Task can re-pin its vendor.
