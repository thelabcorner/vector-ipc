# VectorIPC 0.1.4 W16 — fail-closed completion lengths and recoverable read-header OOM

2026-12-14. **Unreleased candidate. NOT Task or upstream release certified.**

This is a separately hashed follow-on to Wave15's exact-frozen Task/MCP and native qualification evidence. **Do not reinterpret W15 evidence as qualifying W16**.

- W15 native source SHA-256: `19587dff6f65071b5ed47595603450f2dfab8ae2611a4a942984bc2a34e5d88a`.
- W16 native source SHA-256: `02231a5afd6f7081156652657334aba0dfba43ccd798e3e86ae2d6ef6a508b37`.
- W16 fault-test SHA-256: `9bc86c371020a14e79b448c24184e1842f092c4506e8908d376aa575f497fc29`.

## Independent audit findings implemented

1. **Oversized completion fail-closed.** Any supposedly successful `ReadFile`/`WriteFile`/settled completion that reports more bytes than requested now fails `VIPC_ERR_IO`, `ERROR_INVALID_DATA`, preserving the original phase. The check precedes copying from staging to caller; a second check in `io_exact` precedes offset arithmetic. This defends against nonconforming kernel hooks/drivers and malicious test shims: Win32 should not legitimately return an oversized count.
2. **Retryable header allocation OOM.** Receive now pre-reserves the 32-byte header stage before consuming any wire bytes. On its first `HeapAlloc` failure, it releases `read_busy` and returns `OUT_OF_MEMORY/READ_HEADER` with the channel open and frame unconsumed, allowing recovery. A payload-stage `HeapReAlloc` failure after consuming a header remains terminal (no ambiguous frame reuse).
3. **Fault injection.** Test-TU `ReadFile` and `WriteFile` overrides fabricate a single `length+1` or `UINT32_MAX` success in each direction and prove rejection/poison/no payload; warm framed reads/writes validate persistent channel-owned completion `DWORD*`; injected initial read `HeapAlloc` and subsequent payload `HeapReAlloc` failures prove the correct recovery/poison split.

No public C ABI, wire protocol, endpoint trust or Task application business logic changes. Existing W15 channel-owned bounded 256KiB per-direction I/O staging, SRW HANDLE lifetime leases, pre-header send reservation, busy-before-poison, and catastrophic cancellation quarantine remain intact.

## Evidence boundaries

The upstream-integration worktree is `W:\Dev\vectoripc-w15-release-integration` on branch `feat/vectoripc-0.1.4-native-hardening`. W16 `npm test` completed 13/13 CTest tests and installed package-consumer smoke; MSVC `/analyze` and ASan are rerunning for the changed source. W15 already passed source-bound Task frozen 1,080-response ABBA parity, live normalized correctness, authentic 300-second headless holds, extensive native stress and soak, and MSVC analysis/ASan; **none of those substitute for W16 source-bound Task, CI, hosted app or installer acceptance.**

Release blockers remain: upstream immutable reviewed tag; actual Task production vendor re-pin; >=30% native-vs-legacy p95 on every accepted workload (unmet in W15), credible p99/CPU/allocation; W16 stage-specific H5/H6 and 300-second MCP; hosted Tauri/WebView2 E2E and Windows CI/NSIS package verification. Shipping native and SDK previews remain pinned to 0.1.3.
