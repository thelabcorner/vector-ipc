import {spawn} from 'node:child_process';import {copyFileSync,mkdtempSync,readFileSync,rmSync} from 'node:fs';import {tmpdir} from 'node:os';import {resolve,join} from 'node:path';import {createComToolRunner} from '../../extendscript-toolchain/src/comtool-compat.mjs';import assert from 'node:assert/strict';
const root=resolve(import.meta.dirname,'..'),dir=mkdtempSync(join(tmpdir(),'vipc-es-fallout-')),name='VectorIPCExternalObjectFallout_'+process.pid;
copyFileSync(join(root,'build','Release','VectorIPCExternalObject.dll'),join(dir,name+'.dll'));
const endpoint='fallout'+process.pid;
const server=spawn(join(root,'build','Release','vectoripc_ping_bench.exe'),['--server',endpoint,'2'],{cwd:root,windowsHide:true,stdio:['ignore','pipe','pipe']});
let stdout='',stderr='';server.stdout.on('data',d=>stdout+=d);server.stderr.on('data',d=>stderr+=d);
const finished=new Promise((resolve,reject)=>{server.once('error',reject);server.once('exit',code=>resolve(code));});
const COM=createComToolRunner({leaseWaitMs:5000});
const p=x=>JSON.stringify(x.replace(/\\/g,'/'));
const bundle=resolve(root,'../essemble/.artifacts/fallout-full.jsx'),wrapper=join(root,'src','adapters','externalobject','VectorIPC.jsx');
const code=[
'var g=$.global,names=["VectorIPCExternalObject","VectorIPC","ESARR","ESB64","ESCHARS","ESFS","ESHASH","eshttp","ESLOG","ESON","ESON_JSON2","ESRAND","ESSTR","ESUUID","ESPAK","ESPACK","__ESPAK_LIBRARIES__","atob","btoa","JSON","__eshttp_native_v1"],saved=[],i;for(i=0;i<names.length;i++)saved[i]=[Object.prototype.hasOwnProperty.call(g,names[i]),g[names[i]]];var folders=ExternalObject.searchFolders,j=g.JSON,jp=j&&j.parse,js=j&&j.stringify,client=null;',
'try{for(i=0;i<names.length;i++)g[names[i]]=void 0;$.evalFile(new File('+p(wrapper)+'));$.evalFile(new File('+p(bundle)+'));',
'client=g.VectorIPC.load('+p(dir)+','+JSON.stringify(name)+');client.connect('+JSON.stringify(endpoint)+',3000);',
'var input={kind:"fallout",nested:{ok:true},label:String.fromCharCode(0x4e2d,0x6587,0xd83d,0xde00),zero:0};var er=client.requestESON(384,input,3000,{low:4660,high:0});',
'var raw=String.fromCharCode(0,1,2,255,16,128,127),br=client.requestBinaryString(385,raw,3000,{low:22136,high:0},64);var decoded=g.VectorIPC.decodeBase64BinaryString(br.payloadBase64);var hex=g.VectorIPC.decodeBase64Hex(br.payloadBase64);',
'return {host:app.version,structured:er.value.kind===input.kind&&er.value.nested.ok===true&&er.value.label===input.label,binary:decoded===raw,hex:hex,accel:g.ESPAK.config.accel.version,mode:g.ESPAK.mode()};',
'}finally{if(client)try{client.dispose();}catch(e){}try{if(g.ESON&&g.ESON!==saved[9][1])g.ESON.disableNativeGate();}catch(e){}try{if(g.ESCHARS&&g.ESCHARS!==saved[4][1])g.ESCHARS.unload();}catch(e){}ExternalObject.searchFolders=folders;for(i=names.length-1;i>=0;i--){try{if(saved[i][0])g[names[i]]=saved[i][1];else delete g[names[i]];}catch(e){}}if(j){j.parse=jp;j.stringify=js;}}'
].join('\n');
try{const r=await COM.run(['eval','--code',code],{timeoutMs:30000});console.log(JSON.stringify(r));assert.ok(r.ok);const x=r.result;assert.ok(x.structured&&x.binary&&x.hex==='000102ff10807f'&&x.accel==='3'&&x.mode==='native');let timer;try{const status=await Promise.race([finished,new Promise((_,rej)=>timer=setTimeout(()=>rej(Error('server did not finish')),8000))]);assert.equal(status,0,stderr);console.log('VectorIPC real native two-request live test PASS');}finally{clearTimeout(timer)}}finally{if(server.exitCode===null)server.kill();await COM.close();try{rmSync(dir,{recursive:true,force:true})}catch{}}
