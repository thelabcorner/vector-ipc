# VectorIPC

Product-neutral local IPC for scripting hosts and native plug-ins. Transport is separate from product protocol, serializers, and helper lifecycle. Version 0.1.2. License MIT.

Unreleased changes are not part of this contract.

## Do not
- Does not own product operation IDs, payload schemas, serializers, helper spawning/replacement, or application handshake
- Does not invent transport or embed JSON/CBOR/ESON in core
- Do not send product geometry through this adapter. Payload bytes are opaque. No geometry format is defined for this adapter.
- No UXP target unless explicitly requested
- No macOS implementation in v0.1.2 (returns VIPC_ERR_UNSUPPORTED)
- No cross-thread cancellation via destroy

## Version and license
- Product: 0.1.2
- C ABI: 1
- Wire: VIPC/1.0
- ExternalObject adapter: 3
- ExtendScript wrapper: 5
- License: MIT

## Build and test commands
- `npm test`
- `npm run verify`
- `npm run verify:live`
- `npm run test:stress`
- `npm run bench:live`
- `npm run release:manifest`

## Exported API
**C ABI**:
- vipc_abi_version, vipc_status_name, vipc_phase_name, vipc_error_clear, vipc_endpoint_is_valid
- vipc_server_create, vipc_server_destroy, vipc_server_accept
- vipc_client_connect
- vipc_channel_destroy, vipc_channel_is_open, vipc_channel_peer_pid, vipc_channel_peer_session_id
- vipc_channel_send, vipc_channel_receive
- vipc_protocol_validate, vipc_protocol_encode, vipc_protocol_decode, vipc_protocol_status_name

**C++17 façade**: vectoripc::Channel, vectoripc::Server, vectoripc::Error (move-only RAII over C ABI)

**ExternalObject**:
- ESInitialize → "vipc"
- ESGetVersion → 3
- ESFreeMem and ESTerminate are the Adobe string-ownership and shutdown entry points.
- Single method `vipc(command, ...)`. Commands: 0 `INFO`, 1 `CONNECT`, 2 `STAGE_RESET`, 3 `STAGE_APPEND`, 4 `TRANSACT`, 5 `SEND`, 6 `RECEIVE`, 7 `CLOSE`, 8 `TRANSACT_TEXT`.

**JSX wrapper** module functions: `load`, `loadPath`, `open`, `openFromDirectory`, `decodeBase64`, `decodeBase64BinaryString`, `decodeBase64Hex`. Client methods: `info`, `nextCorrelation`, `connect(endpoint, timeoutMs)`, `stageReset`, `stageBinaryString`, `stageByteArray`, `appendBinaryString`, `appendByteArray`, `transact`, `requestByteArray`, `requestBinaryString`, `requestText`, `requestUtf8` (same function as requestText), `requestESON`, `requestJSON` (same function as requestESON), `stageBytes` (same function as stageByteArray), `appendBytes` (same function as appendByteArray), `request` (same function as requestByteArray), `send`, `receive`, `close`, `dispose`.

## Protocol messages
32-byte little-endian header (magic=VIPC, major=1, kind=1-5, flags, operation, correlationId, payloadSize). Opaque payload. Max 16 MiB native. Kinds: REQUEST/RESPONSE/NOTIFY/EVENT/CONTROL. Flag ERROR.

## Adapter limits
- ExternalObject max payload: 262144 bytes
- Logical sessions: 16 (handle = (generation << 4) | slot, generation != 0)
- Staging chunk default/hard max: 256 words = 1536 bytes
- Endpoint max: 80 bytes

## Error codes
`VIPC_OK` (0), `VIPC_ERR_INVALID_ARGUMENT` (1), `VIPC_ERR_INVALID_ENDPOINT` (2), `VIPC_ERR_OUT_OF_MEMORY` (3), `VIPC_ERR_UNSUPPORTED` (4), `VIPC_ERR_NOT_CONNECTED` (5), `VIPC_ERR_BUSY` (6), `VIPC_ERR_TIMEOUT` (7), `VIPC_ERR_CANCEL_STUCK` (8), `VIPC_ERR_ACCESS_DENIED` (9), `VIPC_ERR_ENDPOINT_NOT_FOUND` (10), `VIPC_ERR_ENDPOINT_BUSY` (11), `VIPC_ERR_ENDPOINT_IN_USE` (12), `VIPC_ERR_PEER_CLOSED` (13), `VIPC_ERR_IO` (14), `VIPC_ERR_PROTOCOL_MAGIC` (15), `VIPC_ERR_PROTOCOL_VERSION` (16), `VIPC_ERR_PROTOCOL_INVALID` (17), `VIPC_ERR_PAYLOAD_TOO_LARGE` (18), `VIPC_ERR_BUFFER_TOO_SMALL` (19), `VIPC_ERR_INTERNAL` (20).

Adapter errors are strings `<version>|ERR|<GROUP>|<CODE>`. Codes used: `ARGS|CONNECT`, `ARGS|ENDPOINT`, `ARGS|STAGE_RESET`, `ARGS|STAGE_APPEND`, `ARGS|TRANSACT`, `ARGS|TRANSACT_TEXT`, `ARGS|SEND`, `ARGS|RECEIVE`, `ARGS|CLOSE`, `ARGS|COMMAND`, `ARGS|INFO`, `ARGS|UNKNOWN_COMMAND`, `STATE|SESSION_LIMIT`, `STATE|INVALID_HANDLE`, `STATE|NOT_CONNECTED`, `STATE|BUSY`, `LIMIT|STAGE`, `LIMIT|REQUEST`, `LIMIT|TEXT_REQUEST`, `DATA|TEXT_REQUEST`, `DATA|TEXT_RESPONSE`, `MEMORY|RETURN`, `MEMORY|STAGE`, `MEMORY|RECEIVE`, `PROTOCOL|CORRELATION`.

## Hard limits
- Wire: 16 MiB
- Adapter: 256 KiB
- Endpoint token: 80 bytes, [A-Za-z0-9._-]
- Timeout: 24h*60*60*1000
- Sessions: 16
- Windows pipe buffer default: 64 KiB

macOS is unsupported in 0.1.2 and returns `VIPC_ERR_UNSUPPORTED`.