import {spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {fileURLToPath} from 'node:url';
import {resolve} from 'node:path';
import assert from 'node:assert/strict';
import {listen} from '../index.mjs';
const name='node-bun-'+randomUUID();
const server=await listen(name);
const child=spawn(process.env.BUN_EXECUTABLE||'bun',[fileURLToPath(new URL('./bun-client.mjs',import.meta.url)),name],{stdio:'inherit',env:{...process.env,VECTORIPC_LIBRARY:process.env.VECTORIPC_LIBRARY||resolve('../build/Release/vectoripc_abi1.dll')}});
const exited=new Promise((resolve,reject)=>{child.once('error',reject);child.once('exit',code=>code===0?resolve():reject(new Error('Bun client exited '+code)));});
exited.catch(()=>{});
let peer;
try {
  peer=await server.accept(5000);
  const {message,payload}=await peer.receive(64);
  assert.equal(message.correlationId,0xffffffffffffffffn);
  assert.deepEqual([...payload],[1,0,255,42]);
  await peer.send({...message,kind:2},payload);
  await exited;
  console.log('PASS Node-API server <-> Bun FFI child process');
} finally { if(child.exitCode===null) child.kill(); await Promise.all([peer?.close(),server.close()]); }
