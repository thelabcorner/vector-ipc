# VectorIPC integration manual for coding agents

This is a consumer-oriented engineering contract. Read this page before adding
VectorIPC to an application; then inspect the selected SDK's actual declarations,
implementation and tests at the pinned repository revision. Do not invent an API
from a similarly named package or from an older conversation.

## 1. Select the correct SDK

| Consumer | Entry point | Execution model | Ownership |
|---|---|---|---|
| Node.js 20+ | `js/index.mjs` or `js/index.cjs` | Promise-based native Node-API v8 | await close() |
| Electron main/privileged utility process | same Node-API addon | asynchronous | await close(); keep out of untrusted renderer |
| Bun async service | same Node-API addon | asynchronous | await close() |
| Bun low-overhead worker | `js/bun.mjs`, Library | synchronous bun:ffi | close()/using; library outlives handles |
| Rust | `rust/Cargo.toml`, vectoripc | synchronous; explicit worker threads | RAII, split Reader/Writer |
| Python | `python/vectoripc`, Library | synchronous ctypes | context managers; explicit close |
| .NET 8+ | `dotnet/VectorIPC/VectorIPC.csproj` | synchronous P/Invoke | IDisposable/SafeHandle |
| C/C++ | `include/vectoripc/vipc.h`, `vipc.hpp` | synchronous | explicit destroy / move-only RAII |
| Adobe ExtendScript | existing ExternalObject adapter | host-synchronous | documented adapter session lifecycle |

The JS, Python and .NET additions are source previews. Do not suggest an
unverified npm/PyPI/NuGet version, or assume v0.1.3 release archives contain
these SDKs. Use a full checkout pinned to a verified commit. The Node addon
compiles canonical native C sources outside its js directory; copying js alone
will not build. Linux/macOS currently compile an unsupported transport stub,
not Unix sockets. Do not hide this behind a successful build.

Default to Node-API for asynchronous JS/Bun applications. Bun direct FFI is an
explicit synchronous alternative, not an asynchronous transport. A worker
thread owns its own Library and handles; never share pointer values across
workers. Bun FFI itself is experimental. No application-specific schemas,
authentication, multiplexer or auto-reconnect logic is provided by core.

## 2. Build and integration verification

### Installable Windows x64 distribution preview

Prefer an independently verified, commit-pinned SDK tarball when integrating
into an existing application rather than copying a build directory. From a
clean committed full checkout, run `npm ci --ignore-scripts` and
`npm run pack:sdk` in js. The result includes the native addon, shared DLL,
runtime and type entry points, source commit, per-file SHA-256 manifest, and
an external tarball SHA-256 sidecar. Verify the sidecar against a trusted
artifact source before installing. Use `npm install --ignore-scripts <tarball>`
in the consumer, then import `@thelabcorner/vectoripc`; Bun direct FFI imports
`Library` and `packagedLibraryPath` from `@thelabcorner/vectoripc/bun`.
No registry publication is implied. The Windows x64 preview contains native
binaries; do not substitute them for other platforms/architectures.
Run `npm run test:package -- <tarball> --electron` in the SDK checkout
to verify external installation and runtime/type contracts.

Pin the source commit in the consumer's dependency manifest or vendor record.
Record platform/architecture, native build identity, C ABI and wire version.
Build on the intended target architecture; never assume a native x64 artifact
can load into an ARM64 or 32-bit process.

From the VectorIPC root:

    cmake -S . -B build -DVIPC_BUILD_SHARED=ON -DVIPC_BUILD_EXTERNALOBJECT=OFF
    cmake --build build --config Release
    cmake --install build --config Release --prefix build/install

Windows shared ABI: build/Release/vectoripc_abi1.dll, or
build/install/bin/vectoripc_abi1.dll. On single-config generators adjust the
build path; Linux/macOS library names differ. Supply an explicit trusted
absolute path to shared-library SDKs, e.g. VECTORIPC_LIBRARY for test harnesses.
This variable is not an implicit SDK loader contract.

Node addon:

    cd js
    npm ci --ignore-scripts
    npm run build
    npm test

Source builds require Node.js 20.17+ in the 20.x line, or Node.js 22.9+.
Use the lockfile-pinned node-gyp 12.4.0, which supports Visual Studio 2022
and 2026. An older node-gyp may fail compiler discovery before compilation.
The loader currently expects js/build/Release/vectoripc.node. For Electron
packaging, ensure that exact loader-relative path survives packaging and the
native addon is unpacked from ASAR. Verify actual installed application startup,
not just development mode. ABI stability is not universal artifact compatibility:
test each supported runtime, OS, architecture and packaging configuration.

See individual SDK READMEs for Python, .NET, Rust and native build commands.

## 3. Native contract (do not change in adapters)

| Property | Contract |
|---|---|
| Product version | 0.1.3 native in this source preview; 0.1.4 separate qualification |
| C ABI | 1 |
| Wire | VIPC/1.0; fixed 32-byte little-endian envelope |
| Native descriptor | vipc_message: 24 bytes, offsets 0/4/8/12/16 |
| Native error | vipc_error: 12 bytes, offsets 0/4/8 |
| Hard payload ceiling | 16 MiB; applications should choose smaller per-op limits |
| Endpoint | ASCII [A-Za-z0-9._-], 1–80 characters; public token, not path or secret |
| Native timeout | integer milliseconds, 0–86,400,000 (Rust checked Duration) |
| JS timeout | integer milliseconds, 0–30,000; 0 is poll |
| Operation IDs | 0x100–0xffffffff application-defined; below 0x100 reserved |
| Correlation ID | unsigned 64-bit; use bigint in JS; do not coerce to Number |

Message kinds: REQUEST=1, RESPONSE=2, NOTIFY=3, EVENT=4, CONTROL=5 (reserved).
Flags: NONE=0, ERROR=1; unknown bits rejected. A response echoes the request's
correlation ID; request IDs should be nonzero and unique within the connection
generation. The library does not allocate them or route responses. Payload
schema and application protocol/version negotiation belong to the product.

Do not serialize the 24-byte ABI descriptor directly on the wire. Use the
native codec; the 32-byte wire envelope is distinct. The binding's receive
capacity comes from a local policy, never an untrusted header. A too-small
receive buffer drains the frame: increasing capacity later cannot recover it.

## 4. Exact JS APIs

Import the source entry point relative to your pinned checkout (the package
manifest is private). For TypeScript, use the adjacent declaration files
and a module-resolution configuration that resolves the ESM entry point:

```ts
import { listen, connect } from "./vendor/vector-ipc/js/index.mjs";
import type { Channel, Message } from "./vendor/vector-ipc/js/index.mjs";
```

| API | Return |
|---|---|
| listen(endpoint) | Promise<Server> |
| connect(endpoint, timeoutMs=5000) | Promise<Channel> |
| server.accept(timeoutMs=5000) | Promise<Channel> |
| channel.waitReadable(timeoutMs=5000) | Promise<boolean> |
| channel.send(message, payload: Uint8Array, timeoutMs=5000) | Promise<void> |
| channel.receive(capacity, timeoutMs=5000) | Promise<{message,payload}> |
| channel.receiveInto(buffer: Uint8Array, timeoutMs=5000) | Promise<{message,count}> |
| channel.metadata | {isOpen,peerPid,peerSessionId} |
| server.close(), channel.close() | Promise<void> |

Message shape: {kind:number, operation:number, correlationId:bigint, flags?:number}.
Received messages include flags. Received payload is a Buffer/Uint8Array.
Transport errors preserve status, phase, platformCode, required. Input errors,
overlap, admission exhaustion and closed-handle errors may be ordinary JS
errors, not TransportError. The async public surface currently declares a
TransportError interface, not an exported runtime error constructor; do not
use instanceof TransportError on this entry point. Check numeric status.

Bun direct FFI:

```ts
import { Library } from "./vendor/vector-ipc/js/bun.mjs";
using lib = new Library(trustedAbsoluteDllPath);
using client = lib.connect("my-product", 1000);
client.send({kind:1, operation:0x100, correlationId:1n}, new Uint8Array([1,2]));
const storage = new Uint8Array(4096);
const { message, count } = client.receiveInto(storage, 1000);
```

All FFI operations are synchronous. Library.listen/connect, server.accept,
channel.waitReadable/send/receiveInto/metadata, close and Symbol.dispose are
implemented. There is no FFI Promise API or receive(capacity) convenience
method. All handles must close before unloading the Library. The FFI backend
uses caller-owned non-shared buffers directly during native calls. Do not
transfer opaque native handle references or let them outlive their Library.

## 5. Lifecycle and scheduling

State model: disconnected -> connecting -> authenticated/ready -> draining ->
closed. Any terminal transport failure moves to invalidated/closed; a fresh
connection gets a fresh generation and a fresh application handshake.

- One accept at a time per listener. Accepted channels have independent lifetime.
- One reader-side call per channel: waitReadable OR receive/receiveInto.
- One writer per channel. Reader and writer may overlap.
- Do not call close/destroy concurrently with unmanaged operations. C/C++ and
  synchronous wrappers require the consumer's join/lifetime discipline; Node
  close prevents new work and awaits outstanding admitted operations.
- Node preview: at most 32 active operations/64 MiB native staging process-wide;
  accept/wait/receive limited to 24 operations/48 MiB, leaving capacity for
  connect/send. The API rejects over-admission; do not create an unbounded
  retry loop. These are preview implementation limits, not the native ABI.
- Send snapshots the bytes before returning to JS; receive owns a new
  staging buffer and copies to the JS result. receiveInto then copies into
  caller storage. Neither is promised zero-copy. SharedArrayBuffer is rejected.
- Readiness means at least one byte available, not a complete frame. Wait
  before starting receive on a long-lived idle channel.
- Close is graceful draining, not an interrupt or AbortSignal. Use short
  finite waits, a product shutdown flag, and a bounded shutdown budget.
- Use a monotonic end-to-end deadline spanning connect/handshake/send/receive.
  Never reset the entire budget at every retry or frame stage.

### Single request example (async Node/Electron/Bun)

```js
import { listen, connect } from "./vendor/vector-ipc/js/index.mjs";

const server = await listen("example");
let client, peer;
try {
  const accepting = server.accept(2000).then(channel => (peer = channel));
  // Observe rejection immediately, even while connect is outstanding.
  accepting.catch(() => {});
  try {
    client = await connect("example", 2000);
    await accepting;
  } finally {
    // Observe an outstanding accept rejection even if connect failed.
    await accepting.catch(() => {});
  }
  const request = {kind:1, operation:0x100, correlationId:1n};
  await client.send(request, new Uint8Array([1, 0, 255]), 1000);
  const inbound = await peer.receive(4096, 1000);
  await peer.send({...inbound.message, kind:2}, inbound.payload, 1000);
  const result = await client.receive(4096, 1000);
  if (result.message.kind !== 2 || result.message.correlationId !== 1n)
    throw new Error("unexpected response");
} finally {
  await Promise.allSettled([peer?.close(), client?.close(), server.close()]);
}
```

This is an in-process demonstration with small frames, not a production
multiplexer or authentication implementation. Run independent-process
interop tests for actual application adoption. See js/tests/node.test.mjs
and js/tests/interop_bun.mjs.

### Production request multiplexer design

A single receive loop owns the channel reader slot. A bounded writer queue
owns the writer slot. Assign nonzero bigint correlation IDs, keep a bounded
pending map keyed by (generation, correlation ID), and route only validated
RESPONSE frames to that map. Route EVENT/NOTIFY through separate bounded
handlers. A timed-out pending request can be removed from the application
map without closing the transport if no native framed receive timeout
occurred. Late responses are discarded, not routed to a new request.
On native terminal failure, reject all pending requests of that generation,
stop admission, close and reconnect with capped exponential backoff and
jitter. Do not blindly replay mutating requests: use product-level idempotency
keys or explicit recovery, because a transport failure may occur after the
peer committed the operation.

## 6. Error decision table

The canonical enum is include/vectoripc/vipc.h. Preserve the exact native
status/phase/platform_code (JS/.NET platformCode/PlatformCode) in telemetry.
Do not use localized text or parse error strings to classify failures.

| Native status | Meaning / consumer action |
|---|---|
| 0 OK | Continue |
| 1 INVALID_ARGUMENT / 2 INVALID_ENDPOINT | Fix input; no retry |
| 3 OUT_OF_MEMORY | Bound/reduce work; inspect channel state |
| 4 UNSUPPORTED | Platform or implementation unsupported; fail explicitly |
| 5 NOT_CONNECTED | Invalidate channel and reconnect |
| 6 BUSY | Serialize same-direction calls; no spin retry |
| 7 TIMEOUT | waitReadable: safe false/timeout; accept/connect: handle attempt deadline; framed receive: poisoned; send: treat delivery as ambiguous, inspect and reconnect if invalid |
| 8 CANCEL_STUCK | Terminal/ambiguous operation; retire channel, preserve diagnostics |
| 9 ACCESS_DENIED | Check expected identity and session; do not bypass ACL |
| 10 ENDPOINT_NOT_FOUND / 11 ENDPOINT_BUSY | Bounded connection retry if expected startup |
| 12 ENDPOINT_IN_USE | Another listener owns name; do not silently replace it |
| 13 PEER_CLOSED / 14 IO | Invalidate connection; reconnect only per policy |
| 15 PROTOCOL_MAGIC / 16 PROTOCOL_VERSION / 17 PROTOCOL_INVALID | Fail closed; no attempt to resynchronize malformed stream |
| 18 PAYLOAD_TOO_LARGE | Reject outbound input; on inbound protocol failure retire channel |
| 19 BUFFER_TOO_SMALL | Valid frame drained; required size available; channel synchronized |
| 20 INTERNAL | Treat conservatively, inspect state and diagnostics |

Phases: 0 NONE, 1 ENDPOINT, 2 SECURITY, 3 LISTEN, 4 ACCEPT, 5 CONNECT,
6 WRITE_HEADER, 7 WRITE_PAYLOAD, 8 READ_HEADER, 9 READ_PAYLOAD,
10 CANCEL, 11 WAIT_READABLE. Application errors are valid response frames
with ERROR flag, not native TransportError.

## 7. Runtime-specific integration

**Electron:** load only from the main process or an explicitly privileged
utility process. Keep renderer sandbox and contextIsolation enabled. Preload
exposes a narrow schema-validated product API, never arbitrary DLL paths,
endpoint selection, native handles or generic IPC forwarding. Do not block
main with FFI. Resolve and unpack the native binary at packaging time. Test
actual Electron app lifecycle and installed layout.

**OpenFork/other Node services:** use one long-lived channel per peer/session
where appropriate, multiplex at application level and bound request admission.
Measure idle CPU and event-loop delay, and verify process restart and reconnect.
Native 0.1.3 readiness is polling-based; do not claim 0.1.4 event-driven latency.

**Bun:** prefer the asynchronous Node-API path for event-loop-sensitive
services. Use the direct FFI entry on a dedicated worker where synchronous
calls and explicit allocation/lifetime policy are desired. Use monotonic
deadlines and never pass native pointers through worker messages.

**Rust:** Channel methods require mutable access; split into exactly one
Reader and Writer for full duplex. Move ownership to worker threads. Use
Deadline to budget exchanges. Do not invent async methods on the crate.

**Python:** ctypes calls release the GIL; do not mutate receive buffers during
native use. Use context managers, immutable send bytes and explicit worker
joins. Close rejects active borrows; do not assume that a Python exception
cancels native I/O.

**.NET:** call Library.Load with a trusted absolute path before Listen/Connect.
SafeHandle protects native lifetime during P/Invoke, but disposing does not
interrupt an operation. Never mutate spans while a call uses them. Use bounded
workers, not UI threads.

**C/C++:** use the canonical header or move-only facade. Never destroy
while a native operation is in flight. No hidden worker threads in the core.

## 8. Security boundaries

The native Windows server uses a current-user-only DACL and rejects remote
clients; endpoint names are session-scoped. Client SQOS restricts
impersonation. This is not product authentication. Treat every peer and every
payload as untrusted, even after successful connect. Peer PID/session are
telemetry, not authenticated identities.

Define a product handshake before accepting privileged operations: application
version, capabilities, expected role, and a per-launch secret/challenge with
verified out-of-band provisioning when stronger authentication is required.
Do not log secrets, include them in endpoint names, or implement a generic
"execute shell/host action" bridge by default. Validate payload schema, sizes,
operation authorization, request rate and connection count. Keep transport
auth and application auth distinct.

## 9. Minimum consumer acceptance gate

- Exact pinned checkout and native artifact identity; ABI mismatch fails closed.
- Actual native exchange between independent processes; embedded NUL and
  binary bytes, zero-length payload, full uint64 correlation ID.
- Idle readiness timeout keeps channel usable; framed receive timeout poisons.
- Undersized buffer drains frame and next valid frame still works.
- Full duplex, same-direction overlap rejection, bounded queues and saturation.
- Peer exit, helper restart, generation invalidation and reconnect.
- Shutdown with active operations; no use-after-free or handle leaks.
- Malformed payload, invalid op, invalid endpoint, unauthorized peer action.
- Runtime-specific packaging, native DLL/addon path, platform and architecture.
- Performance: matched baseline, warmups, sample count, p50/p95/p99,
  throughput, idle CPU, allocations, event-loop lag and correctness oracle.

Repo commands: npm test at root for native/adapter/package checks; cargo test
--workspace --locked --all-targets in rust; npm test in js; bun test
tests/bun.test.mjs in js with VECTORIPC_LIBRARY set; bun tests/bun-addon.mjs;
node tests/interop_bun.mjs; electron tests/electron.cjs with
ELECTRON_RUN_AS_NODE unset; Python and .NET commands in their READMEs.
Use the appropriate hosted workflow as an additional gate, not a substitute
for a real product integration test. Native stub tests on Linux do not
certify IPC transport on Linux.

## 10. Agent handoff template

Record the consumer repo and exact commit, selected SDK/backend, OS/arch/runtime,
native version/ABI/wire, artifact path/hash, product endpoint and operation
registry (no secrets), ownership and scheduling model, timeout/retry policy,
test commands/results, performance measurements, and unresolved blockers.
Explicitly distinguish implemented, locally tested, hosted-CI tested,
product-integrated and release-certified. Do not claim production-ready from
a source build alone.

## 11. Authoritative source map

- include/vectoripc/vipc.h: transport and status contract
- include/vectoripc/vipc_protocol.h and docs/PROTOCOL.md: wire and codec
- docs/NATIVE.md and docs/FOREIGN_SDKS.md: native/foreign SDK architecture
- js/index.d.ts, js/bun.d.ts: public JS types
- js/index.cjs, js/native/addon.cc, js/bun.mjs: actual JS ownership and native admission
- js/tests/: executable integration examples and runtime tests
- rust/src/lib.rs and rust/README.md: safe Rust contract
- python/vectoripc/__init__.py and python/README.md: Python contract
- dotnet/VectorIPC/VectorIPC.cs and dotnet/README.md: managed contract
- cmake/VectorIPCShared.cmake and cmake/vectoripc_abi1.def: shared ABI build/export
- AGENTS.md: maintainer rules

If these documents disagree with a pinned implementation, inspect the actual
source and tests, report the discrepancy, and fix documentation with evidence.
Do not silently reinterpret ABI/wire semantics.
