"""Synchronous VectorIPC C ABI v1 bindings. No Python transport implementation."""
from __future__ import annotations

import ctypes as C
import os
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from threading import Lock

MAX_PAYLOAD = 16 * 1024 * 1024
MAX_TIMEOUT_MS = 86_400_000
ABI_VERSION = 1
_U32 = C.c_uint32
_P = C.c_void_p


class _Error(C.Structure):
    _fields_ = [("status", _U32), ("phase", _U32), ("platform_code", _U32)]


class _Message(C.Structure):
    _fields_ = [("kind", _U32), ("flags", _U32), ("operation", _U32),
                ("payload_size", _U32), ("correlation_id", C.c_uint64)]


if C.sizeof(_Error) != 12 or C.sizeof(_Message) != 24 or _Message.correlation_id.offset != 16:
    raise RuntimeError("unsupported VectorIPC ABI layout")


class TransportError(Exception):
    def __init__(self, status: int, phase: int, platform_code: int, *, required: int = 0):
        self.status = status
        self.phase = phase
        self.platform_code = platform_code
        self.required = required
        super().__init__(f"VectorIPC status={status} phase={phase} platform={platform_code}")


def _checked(value: int, maximum: int, name: str) -> int:
    if type(value) is not int or not 0 <= value <= maximum:
        raise ValueError(f"{name} must be an integer in [0, {maximum}]")
    return value


def _timeout(value: int) -> int:
    return _checked(value, MAX_TIMEOUT_MS, "timeout_ms")


@dataclass(frozen=True, slots=True)
class Message:
    kind: int
    operation: int
    correlation_id: int
    flags: int = 0

    def _native(self, length: int) -> _Message:
        return _Message(_checked(self.kind, 5, "kind"),
                        _checked(self.flags, 1, "flags"),
                        _checked(self.operation, 0xFFFFFFFF, "operation"),
                        _checked(length, MAX_PAYLOAD, "payload length"),
                        _checked(self.correlation_id, 0xFFFFFFFFFFFFFFFF, "correlation_id"))


class Library:
    """Load only an explicitly selected native library, not a PATH search."""
    def __init__(self, path: str | os.PathLike[str]):
        resolved = Path(path).resolve(strict=True)
        self._dll = C.CDLL(str(resolved))
        E, M = C.POINTER(_Error), C.POINTER(_Message)
        signatures = {
            "vipc_abi_version": (_U32, []),
            "vipc_endpoint_is_valid": (C.c_int, [C.c_char_p]),
            "vipc_server_create": (_U32, [C.c_char_p, C.POINTER(_P), E]),
            "vipc_server_destroy": (None, [_P]),
            "vipc_server_accept": (_U32, [_P, _U32, C.POINTER(_P), E]),
            "vipc_client_connect": (_U32, [C.c_char_p, _U32, C.POINTER(_P), E]),
            "vipc_channel_destroy": (None, [_P]),
            "vipc_channel_is_open": (C.c_int, [_P]),
            "vipc_channel_peer_pid": (_U32, [_P]),
            "vipc_channel_peer_session_id": (_U32, [_P]),
            "vipc_channel_wait_readable": (_U32, [_P, _U32, E]),
            "vipc_channel_send": (_U32, [_P, M, _P, _U32, E]),
            "vipc_channel_receive": (_U32, [_P, M, _P, _U32, C.POINTER(_U32), _U32, E]),
            "vipc_protocol_validate": (_U32, [M]),
        }
        for name, (restype, argtypes) in signatures.items():
            fn = getattr(self._dll, name)
            fn.restype, fn.argtypes = restype, argtypes
        if self._dll.vipc_abi_version() != ABI_VERSION:
            raise RuntimeError("VectorIPC ABI version mismatch")

    def _endpoint(self, endpoint: str) -> bytes:
        if not isinstance(endpoint, str):
            raise TypeError("endpoint must be a string")
        try:
            encoded = endpoint.encode("ascii")
        except UnicodeEncodeError as exc:
            raise ValueError("invalid endpoint") from exc
        if b"\x00" in encoded or not self._dll.vipc_endpoint_is_valid(encoded):
            raise ValueError("invalid endpoint")
        return encoded

    def listen(self, endpoint: str) -> Server:
        handle, error = _P(), _Error()
        status = self._dll.vipc_server_create(self._endpoint(endpoint), C.byref(handle), C.byref(error))
        _check(status, error)
        return Server(self, handle)

    def connect(self, endpoint: str, timeout_ms: int = 5000) -> Channel:
        handle, error = _P(), _Error()
        status = self._dll.vipc_client_connect(self._endpoint(endpoint), _timeout(timeout_ms),
                                               C.byref(handle), C.byref(error))
        _check(status, error)
        return Channel(self, handle)


def _check(status: int, error: _Error, required: int = 0) -> None:
    if status:
        raise TransportError(status, error.phase, error.platform_code, required=required)


class _Owned:
    _destroy: str

    def __init__(self, library: Library, handle: _P):
        if not handle.value:
            raise RuntimeError("native success returned a null handle")
        self._library, self._handle = library, handle
        self._lock, self._active = Lock(), 0

    @contextmanager
    def _borrow(self):
        # The DLL releases the GIL during calls. Pin the handle until each
        # operation returns; never let close race an in-flight native call.
        with self._lock:
            if not self._handle.value:
                raise RuntimeError("VectorIPC handle is closed")
            self._active += 1
            handle = self._handle
        try:
            yield handle
        finally:
            with self._lock:
                self._active -= 1

    def close(self) -> None:
        with self._lock:
            if self._active:
                raise RuntimeError("cannot close during an active operation; join workers first")
            if self._handle.value:
                getattr(self._library._dll, self._destroy)(self._handle)
                self._handle = _P()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def __del__(self):
        try:
            self.close()
        except Exception:
            pass

    def __copy__(self):
        raise TypeError("native handles cannot be copied")

    def __deepcopy__(self, memo):
        raise TypeError("native handles cannot be copied")


class Server(_Owned):
    _destroy = "vipc_server_destroy"

    def accept(self, timeout_ms: int = 5000) -> Channel:
        result, error = _P(), _Error()
        with self._borrow() as handle:
            status = self._library._dll.vipc_server_accept(handle, _timeout(timeout_ms),
                                                           C.byref(result), C.byref(error))
        _check(status, error)
        return Channel(self._library, result)


class Channel(_Owned):
    _destroy = "vipc_channel_destroy"

    @property
    def is_open(self) -> bool:
        with self._borrow() as handle:
            return bool(self._library._dll.vipc_channel_is_open(handle))

    @property
    def peer_pid(self) -> int:
        with self._borrow() as handle:
            return self._library._dll.vipc_channel_peer_pid(handle)

    @property
    def peer_session_id(self) -> int:
        with self._borrow() as handle:
            return self._library._dll.vipc_channel_peer_session_id(handle)

    def wait_readable(self, timeout_ms: int = 5000) -> bool:
        error = _Error()
        with self._borrow() as handle:
            status = self._library._dll.vipc_channel_wait_readable(handle, _timeout(timeout_ms),
                                                                   C.byref(error))
        if status == 7:
            return False
        _check(status, error)
        return True

    def send(self, message: Message, payload: bytes, timeout_ms: int = 5000) -> None:
        # Immutable bytes keep the buffer stable while ctypes releases the GIL.
        if not isinstance(payload, bytes):
            raise TypeError("send payload must be immutable bytes")
        native, error = message._native(len(payload)), _Error()
        if self._library._dll.vipc_protocol_validate(C.byref(native)):
            raise ValueError("invalid message")
        pointer = C.cast(C.c_char_p(payload), _P) if payload else None
        with self._borrow() as handle:
            status = self._library._dll.vipc_channel_send(handle, C.byref(native), pointer,
                                                          _timeout(timeout_ms), C.byref(error))
        _check(status, error)

    def receive_into(self, buffer: bytearray | memoryview, timeout_ms: int = 5000) -> tuple[Message, int]:
        # Caller-owned storage: no allocation based on untrusted wire lengths.
        view = memoryview(buffer).cast("B")
        if view.readonly:
            raise TypeError("receive buffer must be writable and contiguous")
        length = _checked(view.nbytes, MAX_PAYLOAD, "buffer length")
        storage = (C.c_ubyte * length).from_buffer(view) if length else None
        native, size, error = _Message(), _U32(), _Error()
        with self._borrow() as handle:
            status = self._library._dll.vipc_channel_receive(handle, C.byref(native), storage,
                                                             length, C.byref(size), _timeout(timeout_ms),
                                                             C.byref(error))
        _check(status, error, native.payload_size if status == 19 else 0)
        return Message(native.kind, native.operation, native.correlation_id, native.flags), size.value
