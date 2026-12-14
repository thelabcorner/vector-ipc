import {test,expect} from 'bun:test';
import {randomUUID} from 'node:crypto';
import {Library} from '../bun.mjs';
const path=process.env.VECTORIPC_LIBRARY;
if(!path) throw new Error('VECTORIPC_LIBRARY is required');
test('Bun FFI native contract',()=>{
  const lib=new Library(path);
  try {
    for(const name of ['','bad/path','a\0b','é']) expect(()=>lib.listen(name)).toThrow();
    if(process.platform!=='win32') {try {lib.listen('stub');throw new Error('expected failure');} catch(e){expect(e.status).toBe(4);} return;}
    const name='bun-'+randomUUID();
    using server=lib.listen(name);
    expect(()=>lib.close()).toThrow();
    using client=lib.connect(name);
    using peer=server.accept();
    const msg={kind:1,flags:0,operation:256,correlationId:0xfedcba9876543210n};
    expect(peer.waitReadable(0)).toBe(false);
    client.send(msg,new Uint8Array([1,0,255]));
    expect(peer.waitReadable()).toBe(true);
    const buf=new Uint8Array(32);
    const result=peer.receiveInto(buf);
    expect(result.message).toEqual(msg);
    expect(buf.slice(0,result.count)).toEqual(new Uint8Array([1,0,255]));
    client.send(msg,new Uint8Array([1,2,3]));
    try {peer.receiveInto(new Uint8Array(1));throw new Error('expected failure');} catch(e){expect(e.status).toBe(19);expect(e.required).toBe(3);}
    expect(peer.metadata.isOpen).toBe(true);
    client.send(msg,new Uint8Array(0));
    expect(peer.receiveInto(new Uint8Array(0)).count).toBe(0);
    try {peer.receiveInto(buf,10);throw new Error('expected failure');} catch(e){expect(e.status).toBe(7);}
    expect(peer.metadata.isOpen).toBe(false);
  } finally {lib.close();}
});
