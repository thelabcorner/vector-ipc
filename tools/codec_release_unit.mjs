import assert from 'node:assert/strict';import {readFileSync} from 'node:fs';import vm from 'node:vm';import {resolve} from 'node:path';
const root=resolve(import.meta.dirname,'..'), ctx=vm.createContext({});
const load=(p)=>vm.runInContext(readFileSync(p,'utf8'),ctx,{filename:p});
load(resolve(root,'src/adapters/externalobject/VectorIPC.jsx'));
load(resolve(process.env.VIPC_ESON || resolve(root,'../eson/dist/ESON.jsx')));
load(resolve(process.env.VIPC_ESB64 || resolve(root,'../esb64/dist/vendor-esb64-runtime.js')));
load(resolve(process.env.VIPC_ESCHARS || resolve(root,'../eschars/dist/ESCHARS.jsx')));
const {VectorIPC:v,ESON:json,ESB64:b64,ESCHARS:chars}=ctx;
assert.ok(v&&json&&b64&&chars);
let state=0x12345678,checks=0;
for(let length=0;length<=1024;length++){
 const bytes=Buffer.alloc(length);for(let i=0;i<length;i++){state=(Math.imul(state,1664525)+1013904223)>>>0;bytes[i]=state>>>24;}
 const encoded=bytes.toString('base64');
 assert.equal(v.decodeBase64BinaryString(encoded,b64),bytes.toString('latin1'));checks++;

 assert.equal(v.decodeBase64BinaryString(encoded),bytes.toString('latin1'));checks++;
}
for(const s of ['A','?','A=AA','AA==AAAA'])assert.throws(()=>v.decodeBase64BinaryString(s,b64));
assert.throws(()=>v.decodeBase64Hex('Zg==',chars),/not loaded/);
let called=0;const c=new v.Client({vipc(...args){called++;assert.equal(args[0],8);throw Error('unexpected mock request');},unload(){}});c.handle=1;
assert.throws(()=>c.requestESON(327,undefined,2000,{low:1,high:0},json),/serialized to undefined/);assert.equal(called,0);
const x=json.parse('{"a":[1,true,null,"\\u0000\\ud83d\\ude00"],"b":-0}');assert.equal(x.a[3].length,3);assert.equal(1/x.b,-Infinity);assert.equal(json.parse('{"a":[1]}').a.length,1);
console.log('VectorIPC real codec adapter tests: '+checks+' binary comparisons plus rejection and ESON checks passed');
