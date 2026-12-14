import test from 'node:test';
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
import { randomUUID } from 'node:crypto';
import { listen, connect } from '../index.mjs';
const ep=()=> 'node-'+randomUUID();
const msg={kind:1,operation:256,correlationId:0xfedcba9876543210n};
const win=process.platform==='win32';

test('endpoint validation and unsupported stub',async()=>{
  for(const value of ['', 'a/b','a\0b','é','a'.repeat(81)]) await assert.rejects(listen(value));
  if(!win) await assert.rejects(listen(ep()),e=>e.status===4);
});
test('full duplex, nonblocking event loop, bounded buffer, poison and disposal',{skip:!win},async()=>{
  const name=ep(), server=await listen(name);
  let client, peer;
  try {
    const accepted=server.accept();
    client=await connect(name);
    peer=await accepted;
    assert.equal(peer.metadata.isOpen,true);
    assert.ok(peer.metadata.peerPid>0);
    const pending=peer.waitReadable(100);
    await assert.rejects(peer.receive(8,5),/already active/);
    let tick=false; await delay(5); tick=true;
    assert.equal(tick,true); assert.equal(await pending,false);
    const payload=Buffer.from([1,0,255,3]);
    const a=peer.receive(32), b=client.receive(32);
    const write=client.send(msg,payload); payload.fill(0);
    await Promise.all([write,peer.send({...msg,kind:2},Buffer.from('pong'))]);
    assert.deepEqual((await a).payload,Buffer.from([1,0,255,3]));
    assert.deepEqual((await b).payload,Buffer.from('pong'));
    await client.send(msg,Buffer.from('large'));
    await assert.rejects(peer.receive(1),e=>e.status===19&&e.required===5);
    assert.equal(peer.metadata.isOpen,true);
    await client.send(msg,Buffer.alloc(0));
    const empty=await peer.receiveInto(new Uint8Array(0));
    assert.equal(empty.count,0); assert.equal(empty.message.correlationId,msg.correlationId);
    await assert.rejects(peer.waitReadable(-1));
    await assert.rejects(peer.receive(8,10),e=>e.status===7);
    assert.equal(peer.metadata.isOpen,false);
    await peer.close(); await assert.rejects(peer.receive(1));
  } finally { await Promise.all([peer?.close(),client?.close(),server.close()]); }
});
test('five simultaneous accepts do not starve connect behind libuv pool',{skip:!win},async()=>{
  const names=Array.from({length:5},ep);
  const servers=await Promise.all(names.map(listen)); let clients=[], peers=[];
  try {
    const accepts=servers.map(s=>s.accept(2000));
    clients=await Promise.all(names.map(n=>connect(n,2000)));
    peers=await Promise.all(accepts);
    assert.ok(peers.every(p=>p.metadata.isOpen));
  } finally { await Promise.all([...clients,...peers,...servers].map(h=>h.close())); }
});
test('close waits for active finite operation',{skip:!win},async()=>{
  const name=ep(),server=await listen(name);
  const client=await connect(name),peer=await server.accept();
  try {
    const pending=peer.waitReadable(60);
    const closing=peer.close();
    await assert.rejects(peer.waitReadable(0),/closed|closing/);
    assert.equal(await pending,false);
    await closing; await peer.close();
  } finally {await Promise.all([client.close(),peer.close(),server.close()]);}
});
test('reader saturation reserves progress for connect and rejects excess work',{skip:!win},async()=>{
  const names=Array.from({length:25},ep);
  const servers=await Promise.all(names.map(listen)); let clients=[], peers=[];
  try {
    const accepts=servers.slice(0,24).map(s=>s.accept(1500));
    // Attach handlers before starting more operations.
    const settled=Promise.allSettled(accepts);
    await assert.rejects(servers[24].accept(0),/budget exhausted/);
    // Only eight connect/send lanes are reserved, so connect in bounded groups.
    for(let i=0;i<24;i+=4) clients.push(...await Promise.all(names.slice(i,i+4).map(n=>connect(n,1000))));
    const results=await settled;
    peers=results.filter(r=>r.status==='fulfilled').map(r=>r.value);
    assert.equal(peers.length,24);
  } finally { await Promise.all([...clients,...peers,...servers].map(h=>h.close())); }
});
