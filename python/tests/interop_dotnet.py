"""Actual process boundary: Python client <-> .NET native server."""
import os
import subprocess
import sys
import uuid
from pathlib import Path

from vectoripc import Library, Message

endpoint = "interop-" + uuid.uuid4().hex
server = Path(sys.argv[1]).resolve(strict=True)
with subprocess.Popen(["dotnet", str(server), "echo", endpoint],
                      stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as child:
    try:
        # The client connect has a finite deadline; no blocking stdout read.
        lib = Library(os.environ["VECTORIPC_LIBRARY"])
        with lib.connect(endpoint, 10000) as channel:
            payload = b"Python\x00.NET\xff"
            channel.send(Message(1, 256, 0x123456789ABCDEF0), payload)
            buffer = bytearray(64)
            message, count = channel.receive_into(buffer)
            assert message == Message(2, 256, 0x123456789ABCDEF0)
            assert buffer[:count] == payload
        out, err = child.communicate(timeout=10)
        if child.returncode != 0 or "READY" not in out:
            raise RuntimeError(f"server failed: {err}")
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=5)
print("PASS Python <-> .NET cross-process binary exchange")
