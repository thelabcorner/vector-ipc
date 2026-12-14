# VectorIPC for Python

Python 3.10+ synchronous, dependency-free runtime binding. Build the native
shared library using [the shared ABI guide](../docs/FOREIGN_SDKS.md), then
install locally with `python -m pip install ./python` or add the source
directory to PYTHONPATH.

```python
from vectoripc import Library, Message

lib = Library(r"C:\path\to\vectoripc_abi1.dll")
with lib.listen("example") as server, lib.connect("example") as client:
    with server.accept() as peer:
        client.send(Message(1, 0x100, 1), b"ping")
        storage = bytearray(64)
        message, length = peer.receive_into(storage)
        assert storage[:length] == b"ping"
```

Use `TransportError.status`, `.phase`, `.platform_code` and `.required`
for structured error handling. `wait_readable` returns False on an idle
timeout. Explicit close is idempotent but rejects close during active
operations; join your bounded workers before closing. Send accepts immutable
bytes; receive accepts writable contiguous storage. Do not share or mutate
receive storage during a call.

To test, set VECTORIPC_LIBRARY to the absolute native library path and run
`python -m unittest discover -s tests -v` from this directory.
