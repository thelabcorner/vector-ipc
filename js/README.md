# VectorIPC JavaScript / TypeScript SDK

One native transport, two runtime surfaces. This is a source preview against
native VectorIPC 0.1.3 (C ABI 1 / VIPC/1.0), not an npm registry release.

For agent-driven product integration, read the
[agent integration manual](../docs/AGENT_INTEGRATION.md) first.

## Installable distribution preview (Windows x64)

Build a private, commit-pinned tarball from a clean committed checkout:

```sh
cd js
npm ci --ignore-scripts
npm run pack:sdk
```

The packer rebuilds the addon and shared DLL from an exact Git archive, not
existing binaries. It produces a compiler-free npm tarball and a SHA-256
sidecar under the repository's `build/sdk-distribution/` directory. It does
not publish to npm. The package contains a per-file integrity manifest and
its exact source commit. Binary reproducibility across compiler versions is
not claimed. Windows x64 is the only distributed architecture for now.
The host may still require the Microsoft Visual C++ runtime redistributable.

Install the generated tarball in an independent consumer:

```sh
npm install --ignore-scripts /path/to/thelabcorner-vectoripc-<version>.tgz
```

```ts
import { listen, connect } from "@thelabcorner/vectoripc";
// Bun direct FFI only:
// import { Library, packagedLibraryPath } from "@thelabcorner/vectoripc/bun";
// using lib = new Library(packagedLibraryPath());
```

The distribution loader resolves only its own platform/architecture prebuild.
Use `npm run test:package -- <tarball> --electron` to verify a clean external
installation, integrity, ESM/CommonJS, Bun, Electron and TypeScript contracts.
The Electron app must unpack the native binaries from ASAR; do not load
native code in an untrusted renderer.

## Node.js, Electron, and Bun (asynchronous Node-API)

From the repository root:

```sh
cd js
npm ci --ignore-scripts
npm run build
npm test
npm run test:types
```

Source builds require Node.js 20.17+ in the 20.x line, or Node.js 22.9+,
Python and a supported C/C++ toolchain. The pinned node-gyp 12.4.0
recognizes both Visual Studio 2022 and Visual Studio 2026; use the locked
build dependency rather than an older globally installed node-gyp.
Build from the complete repository because the addon compiles
the canonical native C sources. The addon uses stable Node-API v8, not
V8 or Electron-specific bindings. The same Windows x64 build has been
exercised in Node, Electron's actual main process, and Bun.

```js
import { listen, connect } from './index.mjs';

const server = await listen('example');
let client, peer;
try {
  const accepting = server.accept(5000);
  client = await connect('example', 5000);
  peer = await accepting;
  await client.send({ kind: 1, operation: 0x100, correlationId: 1n },
    new Uint8Array([1, 0, 255]));
  const result = await peer.receive(64, 5000);
  console.log(result.message, result.payload);
} finally {
  await Promise.all([server.close(), client?.close(), peer?.close()]);
}
```

Use in Electron's main process or an explicitly privileged utility process.
Expose only narrowly scoped application operations via a preload bridge;
do not give untrusted renderer code native IPC or arbitrary endpoint access.
Sandboxed renderers cannot load this addon directly.

### Concurrency and ownership

- Each native call is executed on a dedicated, bounded worker thread, not
  the JavaScript thread or libuv's shared worker pool. Completion is marshaled
  through Node-API thread-safe functions.
- One reader-side operation (receive/readiness) and one writer per channel;
  one accept per listener. Overlapping operations reject rather than queue.
- Global admission is bounded: 32 active jobs and 64 MiB of native staging.
  Reader/accept jobs are limited to 24 jobs and 48 MiB, reserving progress
  for connect and send. Excess work rejects immediately.
- Timeouts are integer milliseconds in [0, 30000]. The stricter JS cap
  keeps shutdown bounded. Close stops new submissions, waits for admitted
  operations, and destroys the handle. It is not an interrupt or cancellation.
- Send snapshots bytes before returning to JS. Receive returns an owned
  Buffer or copies into a caller-provided Uint8Array. No JS-managed buffer
  is borrowed by a background native worker. SharedArrayBuffer is rejected.
- Correlation IDs are bigint and never converted to Number. Payloads are
  opaque bytes. Transport failures retain status, phase, platformCode, and
  required buffer capacity. Readiness timeout returns false; a framed timeout
  can poison a channel. Oversized received frames are drained by the native
  engine, not retained for a second receive.
- The staging budget covers native job allocations, not application-owned
  JS buffers or the OS pipe buffer. The current preview uses one thread per
  admitted operation; benchmark and qualify a persistent executor before
  promising high-throughput performance.

## Bun direct FFI (synchronous)

Build the optional native shared ABI from the repository root:

```sh
cmake -S . -B build -DVIPC_BUILD_SHARED=ON -DVIPC_BUILD_EXTERNALOBJECT=OFF
cmake --build build --config Release
```

```ts
import { Library } from './bun.mjs';

using lib = new Library('../build/Release/vectoripc_abi1.dll');
using channel = lib.connect('example', 5000);
channel.send({ kind: 1, operation: 0x100, correlationId: 1n },
  new Uint8Array([1, 2, 3]));
const storage = new Uint8Array(4096);
const { message, count } = channel.receiveInto(storage, 5000);
```

This entry point uses bun:ffi and explicit absolute-path resolution. It
borrows non-shared, caller-owned buffers only during the synchronous native
call. Use `using` or explicit close; all handles must close before the
library can unload. Do not transfer native pointers across worker boundaries.
Direct FFI remains experimental in Bun itself. Run blocking operations in an
application-owned worker; for event-loop-safe operations use the Node-API
entry point, which is separately smoke-tested under Bun.

## Verification

Windows:
- `npm test` — native messaging, reader/writer overlap, readiness, lifecycle,
  event-loop progress, saturation and reserved writer/connect admission.
- Set VECTORIPC_LIBRARY to the absolute path of the shared DLL, then
  `bun test tests/bun.test.mjs`.
- `bun tests/bun-addon.mjs` — asynchronous addon under Bun.
- `node tests/interop_bun.mjs` — Node server and separate Bun FFI client.
- `electron tests/electron.cjs` — real Electron main-process test.
  Ensure ELECTRON_RUN_AS_NODE is unset.

Other platforms currently exercise the unsupported transport stub only.
The native v0.1.4 handle-lifetime and cancellation work remains a separate
release gate; none of these previews implies that it has been ratified.
