import type { Message, Metadata } from './index.d.ts';
export const MAX_PAYLOAD: number;
export const MAX_TIMEOUT_MS: number;
export function packagedLibraryPath(): string;
export class TransportError extends Error { readonly status: number; readonly phase: number; readonly platformCode: number; readonly required: number }
export class Library {
  constructor(path: string);
  listen(endpoint: string): Server;
  connect(endpoint: string, timeoutMs?: number): Channel;
  close(): void;
  [Symbol.dispose](): void;
}
export class Server { private constructor(); accept(timeoutMs?: number): Channel; close(): void; [Symbol.dispose](): void }
export class Channel {
  private constructor();
  readonly metadata: Metadata;
  waitReadable(timeoutMs?: number): boolean;
  send(message: Message, payload: Uint8Array, timeoutMs?: number): void;
  receiveInto(buffer: Uint8Array, timeoutMs?: number): {message: Required<Message>; count: number};
  close(): void;
  [Symbol.dispose](): void;
}
