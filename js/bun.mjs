// Explicit synchronous FFI surface. Use only in a dedicated worker for blocking I/O.
import { dlopen, FFIType as F, ptr } from 'bun:ffi';
import { existsSync, realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
const U = F.u32, P = F.ptr, V = F.void, I = F.i32;
export const MAX_PAYLOAD = 16 * 1024 * 1024;
export const MAX_TIMEOUT_MS = 30000;
// Packaged SDKs contain an explicitly selected, same-architecture C ABI.
export function packagedLibraryPath() {
  if (process.platform !== 'win32' || process.arch !== 'x64')
    throw new Error('No packaged VectorIPC FFI library for this platform/architecture');
  const path = fileURLToPath(new URL('./prebuilds/win32-x64/vectoripc_abi1.dll', import.meta.url));
  if (!existsSync(path)) throw new Error('No packaged DLL; build the shared ABI and pass its explicit path');
  return realpathSync(path);
}
const signature = (args, returns=U) => ({args,returns});
function integer(n,max,name) {
  if (!Number.isInteger(n)||n<0||n>max) throw new RangeError(name);
  return n;
}
const timeout = n => integer(n,MAX_TIMEOUT_MS,'timeoutMs');
function endpoint(name) {
  if (typeof name!=='string'||! /^[A-Za-z0-9._-]{1,80}$/.test(name)) throw new TypeError('invalid endpoint');
  return new TextEncoder().encode(name+'\0');
}
export class TransportError extends Error {
  constructor(status,error,required=0) {
    const e=new DataView(error.buffer);
    super('VectorIPC status='+status+' phase='+e.getUint32(4,true));
    this.name='TransportError'; this.status=status; this.phase=e.getUint32(4,true);
    this.platformCode=e.getUint32(8,true); this.required=required;
  }
}
function check(status,error,required=0) { if(status) throw new TransportError(status,error,required); }
function address(out) {
  const n=out[0];
  if(!n||n>BigInt(Number.MAX_SAFE_INTEGER)) throw new Error('unsupported native pointer');
  return Number(n);
}
function header(message,n) {
  const out=new Uint8Array(24), v=new DataView(out.buffer);
  v.setUint32(0,integer(message.kind,5,'kind'),true);
  v.setUint32(4,integer(message.flags??0,1,'flags'),true);
  v.setUint32(8,integer(message.operation,0xffffffff,'operation'),true);
  v.setUint32(12,integer(n,MAX_PAYLOAD,'payload size'),true);
  if(typeof message.correlationId!=='bigint'||message.correlationId<0n||message.correlationId>0xffffffffffffffffn) throw new RangeError('correlationId');
  v.setBigUint64(16,message.correlationId,true); return out;
}
function parse(m) {
  const v=new DataView(m.buffer); return {kind:v.getUint32(0,true),flags:v.getUint32(4,true),operation:v.getUint32(8,true),correlationId:v.getBigUint64(16,true)};
}
function pointer(b) { return b.byteLength?ptr(b):null; }
const key=Symbol('owner');
class Owned {
  #lib; #handle; #server;
  constructor(k,lib,handle,server) {
    if(k!==key) throw new TypeError('use Library');
    this.#lib=lib; this.#handle=handle; this.#server=server;
  }
  _native() {
    if(!this.#handle) throw new Error('closed handle');
    return [this.#lib._symbols(key),this.#handle];
  }
  close() {
    if(this.#handle) {
      const [s,h]=this._native(); this.#handle=0;
      (this.#server?s.vipc_server_destroy:s.vipc_channel_destroy)(h);
      this.#lib._release(key);
    }
  }
  [Symbol.dispose]() { this.close(); }
}
export class Server extends Owned {
  accept(timeoutMs=5000) {
    const [s,h]=this._native(), e=new Uint8Array(12), out=new BigUint64Array(1);
    check(s.vipc_server_accept(h,timeout(timeoutMs),ptr(out),ptr(e)),e);
    return this._newChannel(address(out));
  }
  #lib;
  constructor(k,lib,h) { super(k,lib,h,true); this.#lib=lib; }
  _newChannel(h) { return this.#lib._channel(key,h); }
}
export class Channel extends Owned {
  constructor(k,lib,h) { super(k,lib,h,false); }
  get metadata() {
    const [s,h]=this._native();
    return {isOpen:!!s.vipc_channel_is_open(h),peerPid:s.vipc_channel_peer_pid(h),peerSessionId:s.vipc_channel_peer_session_id(h)};
  }
  waitReadable(timeoutMs=5000) {
    const [s,h]=this._native(), e=new Uint8Array(12);
    const status=s.vipc_channel_wait_readable(h,timeout(timeoutMs),ptr(e));
    if(status===7) return false; check(status,e); return true;
  }
  send(message,payload,timeoutMs=5000) {
    if(!(payload instanceof Uint8Array)||payload.buffer instanceof SharedArrayBuffer) throw new TypeError('payload must be non-shared Uint8Array');
    const [s,h]=this._native(), m=header(message,payload.byteLength), e=new Uint8Array(12);
    if(s.vipc_protocol_validate(ptr(m))) throw new TypeError('invalid message');
    check(s.vipc_channel_send(h,ptr(m),pointer(payload),timeout(timeoutMs),ptr(e)),e);
  }
  receiveInto(buffer,timeoutMs=5000) {
    if(!(buffer instanceof Uint8Array)||buffer.buffer instanceof SharedArrayBuffer) throw new TypeError('buffer must be non-shared Uint8Array');
    const [s,h]=this._native(), m=new Uint8Array(24), e=new Uint8Array(12), n=new Uint32Array(1);
    const capacity=integer(buffer.byteLength,MAX_PAYLOAD,'capacity');
    const status=s.vipc_channel_receive(h,ptr(m),pointer(buffer),capacity,ptr(n),timeout(timeoutMs),ptr(e));
    check(status,e,status===19?new DataView(m.buffer).getUint32(12,true):0);
    if(n[0]>capacity) throw new Error('native receive count exceeds capacity');
    return {message:parse(m),count:n[0]};
  }
}
export class Library {
  #module; #handles=0;
  constructor(path) {
    if(!['x64','arm64'].includes(process.arch)) throw new Error('Bun FFI currently supports 64-bit hosts');
    const module=dlopen(realpathSync(path),{
      vipc_abi_version:signature([]),
      vipc_server_create:signature([P,P,P]),
      vipc_server_destroy:signature([P],V),
      vipc_server_accept:signature([P,U,P,P]),
      vipc_client_connect:signature([P,U,P,P]),
      vipc_channel_destroy:signature([P],V),
      vipc_channel_is_open:signature([P],I),
      vipc_channel_peer_pid:signature([P]),
      vipc_channel_peer_session_id:signature([P]),
      vipc_channel_wait_readable:signature([P,U,P]),
      vipc_channel_send:signature([P,P,P,U,P]),
      vipc_channel_receive:signature([P,P,P,U,P,U,P]),
      vipc_protocol_validate:signature([P])
    });
    if(module.symbols.vipc_abi_version()!==1) { module.close(); throw new Error('ABI mismatch'); }
    this.#module=module;
  }
  _symbols(k) { if(k!==key||!this.#module) throw new Error('closed library'); return this.#module.symbols; }
  _release(k) { if(k!==key) throw new Error('private'); --this.#handles; }
  _channel(k,h) { if(k!==key) throw new Error('private'); ++this.#handles; return new Channel(key,this,h); }
  listen(name) {
    const s=this._symbols(key), out=new BigUint64Array(1), e=new Uint8Array(12), ep=endpoint(name);
    check(s.vipc_server_create(ptr(ep),ptr(out),ptr(e)),e);
    const h=address(out); ++this.#handles; return new Server(key,this,h);
  }
  connect(name,timeoutMs=5000) {
    const s=this._symbols(key), out=new BigUint64Array(1), e=new Uint8Array(12), ep=endpoint(name);
    check(s.vipc_client_connect(ptr(ep),timeout(timeoutMs),ptr(out),ptr(e)),e);
    return this._channel(key,address(out));
  }
  close() {
    if(this.#handles) throw new Error('close all handles before unloading');
    if(this.#module) {this.#module.close();this.#module=null;}
  }
  [Symbol.dispose]() { this.close(); }
}
