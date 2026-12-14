import {listen,connect} from '../index.mjs';
import assert from 'node:assert/strict';
const endpoint='bun-addon-'+process.pid;
if(process.platform!=='win32') {await assert.rejects(listen(endpoint),e=>e.status===4);}
else {
  const s=await listen(endpoint);
  let c,p;
  try {
    const a=s.accept(); c=await connect(endpoint); p=await a;
    const wait=p.waitReadable(50);
    await new Promise(r=>setTimeout(r,5));
    assert.equal(await wait,false);
    await c.send({kind:1,operation:256,correlationId:99n},new Uint8Array([1,0,2]));
    assert.deepEqual([...(await p.receive(8)).payload],[1,0,2]);
  } finally {await Promise.all([s.close(),c?.close(),p?.close()]);}
}
console.log('PASS Bun asynchronous Node-API backend',Bun.version);
