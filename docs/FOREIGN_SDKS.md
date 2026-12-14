# Foreign-language SDKs (source preview)

VectorIPC has one native implementation and one wire protocol. Language adapters
are ownership and ergonomics layers, not alternate transports.

| Surface | Use | Native dependency |
|---|---|---|
| C/C++ | Native hosts and plug-ins | Static C ABI library (or optional shared ABI) |
| Rust | Native desktop applications and services | Digest-pinned C sources built by Cargo |
| Python 3.10+ | Automation, scientific tooling, test harnesses | Explicitly loaded C ABI 1 shared library |
| .NET 8+ | Windows services, desktop apps, COM and managed plug-ins | Explicitly loaded C ABI 1 shared library |
| Node.js / Electron / Bun | Desktop apps and asynchronous JavaScript services | Node-API v8 addon built from canonical native C |
| Bun FFI | Lightweight synchronous native integration | Explicitly loaded C ABI 1 shared library |
| ExtendScript | Adobe scripting hosts | Existing ExternalObject adapter |

The shared ABI is opt-in and separate from the static library and ExternalObject.
It exports the 16 existing transport/lifecycle symbols and four protocol
symbols, using their existing C calling convention and fixed-width layouts.
Windows uses an explicit export definition; the library filename is
`vectoripc_abi1.dll` (Unix: `libvectoripc_abi1.so` or `.dylib`). An ABI version
check is mandatory before binding. ABI version 1 is independent of the product
version and VIPC/1.0 wire version.

## Build

```sh
cmake -S . -B build -DVIPC_BUILD_SHARED=ON -DVIPC_BUILD_EXTERNALOBJECT=OFF
cmake --build build --config Release
cmake --install build --config Release --prefix build/install
```

Use the absolute path to the installed DLL, or the Windows build output
`build/Release/vectoripc_abi1.dll`. On single-config generators use
`build/libvectoripc_abi1.so` or the corresponding macOS name.

The native transport remains Windows-only; other systems link the explicit
unsupported-operation stub. These are source-preview SDKs for the v0.1.3
native implementation, not existing release assets or registry publications.
The v0.1.4 candidate must independently pass release qualification before
these SDKs are repinned.

## Semantics

- One reader-side operation and one writer may be active concurrently.
  Do not mutate buffers while a native operation uses them. Never destroy a
  native handle while calls are active. Python rejects explicit close while
  borrowed; .NET SafeHandle defers destruction until P/Invoke returns.
- Finite timeouts are milliseconds, 0 through 86,400,000. Readiness timeout
  returns false without poisoning the channel; framed receive timeout can
  poison the channel. Reconnect after terminal failures.
- Receive into application-owned bounded storage. An undersized buffer drains
  the frame and reports the required length; it cannot be retrieved again.
- Payloads are opaque bytes; applications own serialization and correlation.
  Same-user/session security is not application authentication.
- Use a trusted native library path, not an untrusted DLL or arbitrary search
  path. Python and .NET do not implement native peer authentication.
- Both surfaces are synchronous. Use bounded application-owned workers, not
  UI/event-loop threads.

## Next surfaces

Node/Electron and Bun are now source previews; see [the JS SDK](../js/README.md)
for the async Node-API and synchronous Bun FFI contracts. Go/cgo is relevant for native
services, but lower priority until a consumer requires it. JVM/JNI or Panama
should follow demonstrated consumer demand. No new language-specific wire
protocol or platform ABI is warranted.
