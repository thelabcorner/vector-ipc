import assert from 'node:assert/strict';
import {listen,connect} from '@thelabcorner/vectoripc';
const endpoint='dist-'+process.pid;
const server=await listen(endpoint);
let client,peer;
try {
  const accepting=server.accept(2000);
  accepting.catch(()=>{});
  client=await connect(endpoint); peer=await accepting;
  const msg={kind:1,operation:256,correlationId:0xffffffffffffffffn};
  await client.send(msg,new Uint8Array([1,0,255]));
  const frame=await peer.receive(8);
  assert.equal(frame.message.correlationId,msg.correlationId);
  assert.deepEqual([...frame.payload],[1,0,255]);
  console.log('PASS installed ESM addon',process.versions.bun||process.version);
} finally {await Promise.all([server.close(),client?.close(),peer?.close()]);}
