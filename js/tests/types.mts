import { listen, connect, type Channel, type Message, type TransportError } from "../index.mjs";
import { Library, type Channel as FfiChannel } from "../bun.mjs";

async function nodeContract(endpoint: string): Promise<void> {
  const server = await listen(endpoint);
  const channel: Channel = await connect(endpoint);
  const message: Message = { kind: 1, operation: 0x100, correlationId: 1n };
  await channel.send(message, new Uint8Array(1));
  const frame = await channel.receive(16);
  const id: bigint = frame.message.correlationId;
  void id;
  await channel.close();
  await server.close();
}

function ffiContract(path: string): void {
  using library = new Library(path);
  using channel: FfiChannel = library.connect("types");
  const result = channel.receiveInto(new Uint8Array(16));
  const id: bigint = result.message.correlationId;
  void id;
}

function nativeError(error: TransportError): number {
  return error.status;
}

void nodeContract; void ffiContract; void nativeError;
