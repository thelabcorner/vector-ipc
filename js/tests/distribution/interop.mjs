import {spawn} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import assert from 'node:assert/strict';
import {listen} from '@thelabcorner/vectoripc';
const endpoint='dist-interop-'+process.pid;
const server=await listen(endpoint);
const child=spawn(process.env.BUN_EXECUTABLE||'bun',[fileURLToPath(new URL('./interop-client.mjs',import.meta.url)),endpoint],{stdio:'inherit'});
const exited=new Promise((resolve,reject)=>{
  child.once('error',reject);
  child.once('exit',code=>code===0?resolve():reject(Error('Bun client exited '+code)));
});
exited.catch(()=>{});
let peer;
try {
  peer=await server.accept(5000);
  const {message,payload}=await peer.receive(64);
  assert.equal(message.correlationId,0xffffffffffffffffn);
  assert.deepEqual([...payload],[1,0,255,42]);
  await peer.send({...message,kind:2},payload);
  await exited;
  console.log('PASS installed Node-API server <-> installed Bun FFI child');
} finally {
  if(child.exitCode===null) child.kill();
  await Promise.all([peer?.close(),server.close()]);
}
