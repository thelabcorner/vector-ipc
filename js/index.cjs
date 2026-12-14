'use strict';
const { resolve } = require('node:path');
const { existsSync } = require('node:fs');
const { Buffer } = require('node:buffer');
const packaged = resolve(__dirname, 'prebuilds', process.platform + '-' + process.arch, 'vectoripc.node');
const development = resolve(__dirname, 'build/Release/vectoripc.node');
// A staged SDK is closed over its own prebuild, not the host's PATH.
const isDistribution = existsSync(resolve(__dirname, 'sdk-manifest.json'));
if (isDistribution && !existsSync(packaged))
  throw new Error('VectorIPC SDK has no prebuild for ' + process.platform + '-' + process.arch);
const native = require(isDistribution ? packaged : development);
const MAX_PAYLOAD = 16 * 1024 * 1024;
const MAX_TIMEOUT_MS = 30000;
const token = Symbol('VectorIPC owner');
class Owned {
  #handle;
  #pending = new Set();
  #closed = false;
  #closing;
  constructor(key, handle) {
    if (key !== token) throw new TypeError('Use listen/connect/accept');
    this.#handle = handle;
  }
  async _run(op, timeout, message = null, data = null) {
    if (this.#closed) throw new Error('VectorIPC handle is closing or closed');
    const promise = native.submit(op, this.#handle, null, timeout, message, data);
    this.#pending.add(promise);
    try { return await promise; } finally { this.#pending.delete(promise); }
  }
  _metadata() {
    if (this.#closed) throw new Error('VectorIPC handle is closing or closed');
    return native.metadata(this.#handle);
  }
  close() {
    if (!this.#closing) {
      this.#closed = true;
      this.#closing = Promise.allSettled([...this.#pending]).then(() => {
        native.close(this.#handle);
        this.#handle = null;
      });
    }
    return this.#closing;
  }
}
class Server extends Owned {
  async accept(timeoutMs = 5000) {
    return new Channel(token, await this._run(2, timeoutMs));
  }
}
class Channel extends Owned {
  get metadata() { return this._metadata(); }
  async waitReadable(timeoutMs = 5000) { return this._run(3, timeoutMs); }
  async send(message, payload, timeoutMs = 5000) {
    if (!Buffer.isBuffer(payload) && !(payload instanceof Uint8Array)) throw new TypeError('payload must be Uint8Array');
    if (payload.byteLength > MAX_PAYLOAD) throw new RangeError('payload too large');
    if (payload.buffer instanceof SharedArrayBuffer) throw new TypeError('shared payload storage is unsupported');
    // The addon snapshots this view before returning to JS.
    const view = Buffer.isBuffer(payload) ? payload : Buffer.from(payload.buffer, payload.byteOffset, payload.byteLength);
    await this._run(4, timeoutMs, { ...message, flags: message.flags ?? 0 }, view);
  }
  async receive(capacity, timeoutMs = 5000) { return this._run(5, timeoutMs, null, capacity); }
  async receiveInto(buffer, timeoutMs = 5000) {
    if (!(buffer instanceof Uint8Array)) throw new TypeError('buffer must be Uint8Array');
    if (buffer.buffer instanceof SharedArrayBuffer) throw new TypeError('shared receive storage is unsupported');
    const {message, payload} = await this.receive(buffer.byteLength, timeoutMs);
    buffer.set(payload);
    return {message, count: payload.byteLength};
  }
}
async function listen(endpoint) { return new Server(token, await native.submit(0, null, endpoint, 0, null, null)); }
async function connect(endpoint, timeoutMs = 5000) { return new Channel(token, await native.submit(1, null, endpoint, timeoutMs, null, null)); }
module.exports = {listen, connect, Server, Channel, MAX_PAYLOAD, MAX_TIMEOUT_MS};
