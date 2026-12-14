# vectoripc-sys

Raw Rust FFI bindings for the VectorIPC C ABI v1 (`VIPC/1.0`), with a
reproducible, offline native build.

## Provenance & reproducibility

- `vendor/` contains a minimal vendored copy of the upstream native
  sources, byte-identical to
  [thelabcorner/vector-ipc](https://github.com/thelabcorner/vector-ipc)
  tag `v0.1.3` (commit `13696f3e2d6965961db924ffab5f690ec628a3d7`):
  the two public headers, `src/core/vipc_protocol.c`,
  `src/core/vipc_status.c`, the Windows pipe transport, the POSIX
  unsupported stub, and the MIT `LICENSE`.
- `vendor/MANIFEST.sha256` records the upstream repository/tag/commit
  and the SHA-256 of every vendored file. `build.rs` verifies all
  digests (self-contained SHA-256, known-vector checked) before
  compiling and fails on any mismatch. Regenerate the manifest only
  from a verified upstream tag tree.
- No network fetch, git checkout, sibling path, or workstation-specific
  path is involved in a routine build. The only external build input
  is the `cc` compiler-driver crate, pinned exactly by the committed
  `Cargo.lock`; after the registry cache is warm, build with
  `--locked --offline`. When built as a member of the `rust/`
  workspace, the workspace `rust/Cargo.lock` governs instead; the
  crate-local lock keeps a standalone copy of this crate buildable
  (verified by building a copy outside the repository).
- Source list and flags mirror the upstream CMake `vectoripc` static
  library: MSVC `/W4 /WX /sdl`, GCC/Clang
  `-Wall -Wextra -Wpedantic -Wshadow -Wconversion`, Windows defines
  `WIN32_LEAN_AND_MEAN`, `NOMINMAX`, `_WIN32_WINNT=0x0601`, and a
  Windows-target public link to `advapi32`. One documented deviation:
  CMake's `/guard:cf` is an INTERFACE link option there and Cargo
  does not propagate it through a sys crate; consumers needing
  Control Flow Guard add it at their final link.
- The ExtendScript ExternalObject adapter and its ESABI FetchContent
  dependency are excluded by construction.

## Layout

- `src/raw.rs` — raw ABI declarations mirroring
  `include/vectoripc/vipc.h` and `vipc_protocol.h` exactly
  (compile-time layout locks: `vipc_error` 12 B, `vipc_message` 24 B).
- `src/lib.rs` — wiring only (`pub mod raw; pub use raw::*;`).
- `build.rs` — manifest verification + native compilation to the
  `vectoripc` static library.
- `tests/` — layout locks plus a synthetic in-process ping/echo over
  a live Windows named pipe. The upstream `npm test` CMake gate
  remains the canonical native regression suite.

## Use

```toml
[dependencies]
vectoripc-sys = { path = "../vector-ipc/rust/vectoripc-sys" }
```

This is a `-sys` crate: every function is `unsafe extern "C"`. Safe
ownership, timeouts, and product protocol belong in a wrapper crate
above it. Operation IDs `>= VIPC_APP_OPERATION_MIN` (`0x100`) are
application-owned; this crate freezes none. The POSIX transport is
the upstream explicit-`UNSUPPORTED` stub until the Unix-domain
transport lands upstream — do not claim portability.

## Verify

```powershell
cargo test --locked --offline
```
