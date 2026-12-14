// Verify installation and runtime behavior in an independent consumer directory.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const js=fileURLToPath(new URL('../',import.meta.url));
const npm=process.env.npm_execpath;
if(!npm||!process.argv[2]) throw Error('Usage: npm run test:package -- <tarball> [--electron]');
const tarball=resolve(process.argv[2]), electron=process.argv[3]==='--electron';
const sha=file=>createHash('sha256').update(readFileSync(file)).digest('hex');
assert.equal(sha(tarball),readFileSync(tarball+'.sha256','utf8').split(/\s+/)[0],'tarball SHA-256');
const consumer=mkdtempSync(join(tmpdir(),'vectoripc-consumer-'));
function run(exe,args,cwd=consumer,env=process.env) {
  execFileSync(exe,args,{cwd,env,stdio:'inherit',timeout:180000});
}
function files(dir) {
  return readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(join(dir,e.name)):[join(dir,e.name)]);
}
try {
  writeFileSync(join(consumer,'package.json'),'{"private":true,"type":"module"}\n');
  run(process.execPath,[npm,'install','--ignore-scripts','--offline','--no-audit','--no-fund',tarball]);
  const installed=join(consumer,'node_modules','@thelabcorner','vectoripc');
  const manifest=JSON.parse(readFileSync(join(installed,'sdk-manifest.json'),'utf8'));
  assert.equal(manifest.schema,1);
  assert.equal(manifest.abiVersion,1);
  assert.equal(manifest.wireVersion,'1.0');
  assert.equal(manifest.nodeApiVersion,8);
  assert.equal(manifest.sourceCommit,execFileSync('git',['rev-parse','HEAD'],{cwd:js,encoding:'utf8'}).trim(),'artifact source commit');
  assert.equal(manifest.packageVersion,manifest.nativeVersion+'-sdk.g'+manifest.sourceCommit.slice(0,12));
  assert.equal(manifest.platform,'win32'); assert.equal(manifest.architecture,'x64');
  const expected=manifest.files.map(x=>x.path).sort();
  const actual=files(installed).map(file=>relative(installed,file).replaceAll('\\','/')).filter(x=>x!=='sdk-manifest.json').sort();
  assert.deepEqual(actual,expected,'installed file set');
  for(const item of manifest.files) {
    assert.equal(readFileSync(join(installed,item.path)).length,item.bytes,item.path+' length');
    assert.equal(sha(join(installed,item.path)),item.sha256,item.path+' SHA-256');
  }
  const fixtures=join(js,'tests','distribution');
  for(const entry of readdirSync(fixtures)) cpSync(join(fixtures,entry),join(consumer,entry));
  run(process.execPath,['consumer.mjs']);
  run(process.execPath,['consumer.cjs']);
  run('bun',['consumer.mjs']);
  run('bun',['ffi.mjs']);
  run(process.execPath,['interop.mjs']);
  // Type declarations resolve through the installed package, not source paths.
  run(process.execPath,[join(js,'node_modules','typescript','bin','tsc'),'--noEmit','--strict','--module','NodeNext','--target','ES2022','--lib','ES2022,ESNext.Disposable','types.mts','types.cts']);
  if(electron) {
    const env={...process.env}; delete env.ELECTRON_RUN_AS_NODE;
    run(process.execPath,[npm,'exec','--yes','--package=electron@45.3.4','--','electron','electron.cjs'],consumer,env);
  }
  console.log('PASS isolated SDK tarball, hashes, installed runtime and type contracts');
} finally { rmSync(consumer,{recursive:true,force:true}); }
