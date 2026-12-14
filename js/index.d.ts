export const MAX_PAYLOAD: number;
export const MAX_TIMEOUT_MS: number;
export interface Message { kind: number; operation: number; correlationId: bigint; flags?: number }
export interface TransportError extends Error { status: number; phase: number; platformCode: number; required: number }
export interface Metadata { isOpen: boolean; peerPid: number; peerSessionId: number }
export class Server {
  private constructor();
  accept(timeoutMs?: number): Promise<Channel>;
  close(): Promise<void>;
}
export class Channel {
  private constructor();
  readonly metadata: Metadata;
  waitReadable(timeoutMs?: number): Promise<boolean>;
  send(message: Message, payload: Uint8Array, timeoutMs?: number): Promise<void>;
  receive(capacity: number, timeoutMs?: number): Promise<{message: Required<Message>; payload: Uint8Array}>;
  receiveInto(buffer: Uint8Array, timeoutMs?: number): Promise<{message: Required<Message>; count: number}>;
  close(): Promise<void>;
}
export function listen(endpoint: string): Promise<Server>;
export function connect(endpoint: string, timeoutMs?: number): Promise<Channel>;
