# VectorIPC for .NET

.NET 8+ synchronous P/Invoke surface with SafeHandle ownership and pinned
Span buffers. Build the shared native library using
[the shared ABI guide](../docs/FOREIGN_SDKS.md). Reference
`VectorIPC/VectorIPC.csproj` from your project.

```csharp
using VectorIPC;

Library.Load(@"C:\path\to\vectoripc_abi1.dll");
using var server = Library.Listen("example");
using var client = Library.Connect("example");
using var peer = server.Accept();
client.Send(new Message(1, 0x100, 1), "ping"u8);
Span<byte> buffer = stackalloc byte[64];
var (header, count) = peer.ReceiveInto(buffer);
```

The first successful Library.Load pins the selected native library for the
process lifetime. Calls use SafeHandle so disposal cannot destroy an in-flight
native operation. Join workers for deterministic shutdown; disposing is not
an interrupt or native cancellation request. Never mutate span storage while
the operation is active. All operations have finite deadlines.

Set VECTORIPC_LIBRARY to the absolute native library path and run
`dotnet run --project VectorIPC.Tests -c Release` from this directory.
