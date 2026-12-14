import {Library} from '../bun.mjs';
import assert from 'node:assert/strict';
const lib=new Library(process.env.VECTORIPC_LIBRARY);
try {
  using client=lib.connect(process.argv[2]);
  client.send({kind:1,operation:256,correlationId:0xffffffffffffffffn},new Uint8Array([1,0,255,42]));
  const buf=new Uint8Array(64);
  const {message,count}=client.receiveInto(buf);
  assert.equal(message.kind,2); assert.equal(message.correlationId,0xffffffffffffffffn);
  assert.deepEqual([...buf.slice(0,count)],[1,0,255,42]);
} finally {lib.close();}
