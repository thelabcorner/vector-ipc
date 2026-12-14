# W14 — Channel-owned Windows overlapped I/O memory lifetime

Status: **isolated uncommitted experimental hardening; NOT a certified upstream VectorIPC release**.

## Defects found during independent read-only W12 review

1. A Windows `ReadFile`/`WriteFile` with `OVERLAPPED` can continue referencing its passed byte buffer after `CancelIoEx`/a bounded 25ms settle fails and the synchronous VectorIPC operation returns `VIPC_ERR_CANCEL_STUCK`. The W12 destructor quarantined the embedded `OVERLAPPED` and events, but caller-managed payloads and stack header/drain buffers remained kernel-addressable. The W12 test itself intentionally leaked its mode-3 caller payload as a workaround. Rust Task adapter sends temporary `Vec`s and reads into stack memory; this was a real cross-FFI use-after-return risk.
2. An overlapping same-direction call could pass `is_open()` before another operation poisoned/closed the pipe, then acquire the released busy slot and reset the original unsignaled `OVERLAPPED`/event/`pending` flag. That erased the quarantine and made the destructor reclaim kernel-owned memory. The public C API promises `BUSY` for concurrent same-direction use, so this defect is not excused by the Rust wrapper's `&mut` caller discipline.

## Implemented changes

- Each channel now owns one persistent read and one persistent write staging buffer; capacity grows with the largest I/O seen on each direction, reusing storage between settled operations. Per-direction `read_busy`/`write_busy` gates serialize buffer growth and reuse.
- Every framed asynchronous `ReadFile` writes into the channel read staging buffer and copies completed bytes to the caller **only after successful completion**. Every `WriteFile` copies the source bytes into the channel write staging buffer before issuing the kernel call. This includes stack headers, caller payloads, and frame-drain chunks.
- Win32's completion-count output `DWORD` passed into `ReadFile`/`WriteFile` is channel-owned too (`read_io_done`/`write_io_done`), rather than an escaping local stack address. `GetOverlappedResult` still only writes its synchronous return-count argument while its call is active.
- If cancellation fails to settle, `vipc_channel_destroy` retains the entire channel, both stage buffers, events and `OVERLAPPED`s until kernel settlement; no caller pointer is retained. A normal fully settled destruction frees both buffers. Intentionally leaking an unsettled channel remains a fail-safe, not a leak-free cleanup design.
- `wait_readable`, `send`, and `receive` claim their read/write busy flag **before** the open/poison check. The post-CAS check rejects stale callers without resetting any pending operation. Send's protocol validation runs after post-CAS open check and releases the busy flag on validation errors, preserving post-close `NOT_CONNECTED` semantics.
- The standalone Test-TU fault suite now asserts channel staging ownership in both framed send/receive and frees the send caller allocation even for `CANCEL_STUCK`, rather than leaking it. Post-failure read/write calls assert that the pending flags are not rewritten.

## Verification

Native source SHA-256: `34971616ec93c03b888fa8c45da083d5f7a6d2e46da44c4bbbfed41bc528dc51`.
Fault test SHA-256: `f866b6d244cda2e4c921b6727554eab335a7d9ff7be72ca937ac3610e4f185fb`.
MSVC Release `cmake --build build-wave11 --config Release --parallel 4` succeeded with checked-in source changes.
`ctest --test-dir build-wave11 -C Release --output-on-failure` final rerun: **10/10 passed** (including 16s readiness stress). An intermediate run failed readiness stress because send protocol validation ran before the new open-state check, producing a non-`NOT_CONNECTED` error after peer close; that behavior was corrected and the full suite rerun passed.

Task isolated Wave14 staging: `W:\Dev\task-vipc-014-ss5Bmy`, SHA-verified 29/29 provenance checks, Task shipping 0.1.3 vendor still untouched. This is a new derivation of upstream candidate commit `ed040a3863985b13ce25989210472b4cab96bea7`, not an upstream release.

## Platform contract references

- [Microsoft — CancelIoEx](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelioex): returning from the cancellation request does not settle the canceled I/O and does not authorize reuse/free of its OVERLAPPED structure.
- [Microsoft — ReadFile](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-readfile): its destination must remain valid throughout a pending asynchronous read.
- [Microsoft — WriteFile](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-writefile): its source buffer must remain valid throughout a pending write.

## Remaining limits

- The published C and Rust API still excludes caller-concurrent `vipc_channel_destroy` versus in-flight operations and server destroy versus accept; per-channel pipe `HANDLE` syscalls are gated, but *object* lifetime is caller managed. The Task Rust wrapper uses exclusive borrowing and joins listener threads before server drop.
- The listener `listen_pipe` lacks a native shared/exclusive lifetime gate. Its no-concurrent-destroy contract must remain explicit and the older claim that quarantine prevents every destroy-vs-accept UAF was incorrect.
- `CancelIoEx` and `CloseHandle` do not necessarily synchronously finish a kernel operation. A catastrophic stuck operation may therefore leak up to its reserved channel stage buffers instead of risking an invalid kernel pointer. No leak-free reaper is implemented here.
- No claim of Task application-level 300-second survival, hosted Tauri/WebView/installer acceptance, H5/H6 deadline coverage, saturated clients, uninstrumented final performance gate, or official source/version tag. Do not promote or re-pin without those tests and independent source review.
