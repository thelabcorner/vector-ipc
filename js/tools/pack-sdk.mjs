// Build a private, commit-pinned Windows x64 SDK tarball from an exact Git tree.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const npm = process.env.npm_execpath;
const run = (exe, args, cwd=root, capture=false) => execFileSync(exe,args,{
  cwd, encoding:'utf8', stdio:capture?['ignore','pipe','inherit']:'inherit',
  timeout: 600000, maxBuffer: 16*1024*1024,
});
const npmRun = (args,cwd,capture=false) => run(process.execPath,[npm,...args],cwd,capture);
const git = (...args) => run('git',args,root,true).trim();
const hash = file => createHash('sha256').update(readFileSync(file)).digest('hex');
function putJson(path, value) { writeFileSync(path,JSON.stringify(value,null,2)+'\n'); }
function files(dir) {
  return readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(join(dir,e.name)):[join(dir,e.name)]);
}
function requireX64Pe(path) {
  const bytes=readFileSync(path);
  if(bytes.length<64 || bytes.readUInt16LE(0)!==0x5a4d) throw Error('Not a PE image: '+path);
  const off=bytes.readUInt32LE(60);
  if(off+6>bytes.length || bytes.readUInt32LE(off)!==0x4550 || bytes.readUInt16LE(off+4)!==0x8664)
    throw Error('Not a Windows x64 image: '+path);
}

if(process.platform!=='win32'||process.arch!=='x64') throw Error('Distribution currently supports Windows x64 only');
if(!npm) throw Error('Run using npm run pack:sdk');
if(process.argv.length>3) throw Error('Usage: npm run pack:sdk -- [output-directory]');
if(git('status','--porcelain','--untracked-files=normal')) throw Error('Commit source changes before building SDK distribution');
const commit=git('rev-parse','HEAD');
const output=resolve(process.argv[2] || join(root,'build','sdk-distribution'));
const temp=mkdtempSync(join(tmpdir(),'vectoripc-sdk-'));
try {
  const source=join(temp,'source'), stage=join(temp,'package');
  mkdirSync(source); mkdirSync(stage);
  const archive=join(temp,'source.tar');
  run('git',['archive','--format=tar','--output='+archive,commit]);
  run('tar',['-xf',archive,'-C',source]);
  // Exact archive, fresh dependencies, fresh native builds: no reused binaries.
  const js=join(source,'js'), build=join(temp,'native-build');
  npmRun(['ci','--ignore-scripts','--no-audit','--no-fund'],js);
  npmRun(['run','build'],js);
  run('cmake',['-S',source,'-B',build,'-A','x64','-DVIPC_BUILD_SHARED=ON','-DVIPC_BUILD_EXTERNALOBJECT=OFF','-DVIPC_BUILD_TESTS=OFF','-DVIPC_BUILD_BENCHMARKS=OFF']);
  run('cmake',['--build',build,'--config','Release','--target','vectoripc_abi1','--parallel','4']);
  const nativeVersion=JSON.parse(readFileSync(join(source,'package.json'),'utf8')).version;
  const sourceManifest=JSON.parse(readFileSync(join(js,'package.json'),'utf8'));
  if(sourceManifest.version!==nativeVersion) throw Error('SDK/native version mismatch');
  const header=readFileSync(join(source,'include','vectoripc','vipc.h'),'utf8');
  const protocol=readFileSync(join(source,'include','vectoripc','vipc_protocol.h'),'utf8');
  const macro=(text,name)=>text.match(new RegExp('^#define '+name+' (.+)$','m'))?.[1]?.trim();
  if(macro(header,'VIPC_VERSION_STRING')!==JSON.stringify(nativeVersion)||
     macro(header,'VIPC_ABI_VERSION')!=='1u'||
     macro(protocol,'VIPC_WIRE_MAJOR')!=='1u'||macro(protocol,'VIPC_WIRE_MINOR')!=='0u')
    throw Error('Native version/ABI/wire contract mismatch');
  const version=nativeVersion+'-sdk.g'+commit.slice(0,12);
  const prebuild=join(stage,'prebuilds','win32-x64');
  mkdirSync(prebuild,{recursive:true});
  const addon=join(js,'build','Release','vectoripc.node');
  const dll=join(build,'Release','vectoripc_abi1.dll');
  for(const binary of [addon,dll]) {
    requireX64Pe(binary);
    cpSync(binary,join(prebuild,basename(binary)));
  }
  const entries=['index.cjs','index.mjs','index.d.ts','index.d.mts','bun.mjs','bun.d.ts','bun.d.mts'];
  for(const entry of entries) cpSync(join(js,entry),join(stage,entry));
  cpSync(join(js,'index.d.ts'),join(stage,'index.d.cts'));
  cpSync(join(source,'LICENSE'),join(stage,'LICENSE'));
  cpSync(join(source,'docs','AGENT_INTEGRATION.md'),join(stage,'AGENT_INTEGRATION.md'));
  const repo='https://github.com/thelabcorner/vector-ipc';
  const manifest={
    name:sourceManifest.name, version, private:true, type:'module', license:'MIT',
    description:'VectorIPC Windows x64 native SDK (commit-pinned distribution preview)',
    repository:{type:'git',url:repo+'.git'},
    engines:sourceManifest.engines, os:['win32'], cpu:['x64'],
    main:'./index.cjs', types:'./index.d.ts',
    exports:{
      '.':{import:{types:'./index.d.mts',default:'./index.mjs'},require:{types:'./index.d.cts',default:'./index.cjs'}},
      './bun':{types:'./bun.d.mts',import:'./bun.mjs'},
      './sdk-manifest.json':'./sdk-manifest.json',
    },
    files:[...entries,'index.d.cts','prebuilds','LICENSE','README.md','AGENT_INTEGRATION.md','sdk-manifest.json']
  };
  putJson(join(stage,'package.json'),manifest);
  writeFileSync(join(stage,'README.md'),[
    '# VectorIPC Windows x64 SDK preview',
    '',
    'Native version: '+nativeVersion+' | C ABI 1 | VIPC/1.0 | source '+commit,
    '',
    'Install this local tarball with npm install --ignore-scripts <path-to-tarball>.',
    'No native compiler, install script or npm runtime dependency is needed.',
    'The host may require the Microsoft Visual C++ runtime redistributable.',
    'Use import { listen, connect } from "@thelabcorner/vectoripc";',
    'CommonJS: require("@thelabcorner/vectoripc").',
    'Bun direct FFI: import { Library, packagedLibraryPath } from "@thelabcorner/vectoripc/bun";',
    'Then construct new Library(packagedLibraryPath()). FFI is synchronous; use a worker.',
    'For asynchronous Bun, use the main Node-API entry point.',
    '',
    'Read AGENT_INTEGRATION.md before integrating. Source-relative paths in that',
    'manual refer to the complete repository checkout, not this tarball.',
    'Pinned source documentation: '+repo+'/tree/'+commit,
    '',
    'Electron: unpack prebuilds/** from ASAR and load only in a privileged process.',
    'The package is a distribution preview, not a registry or native v0.1.4 release.',
    'Validate sdk-manifest.json and the external tarball SHA-256 before deployment.',
    ''
  ].join('\n'));
  const records=files(stage).map(file=>({path:relative(stage,file).replaceAll('\\','/'),bytes:readFileSync(file).length,sha256:hash(file)})).sort((a,b)=>a.path.localeCompare(b.path,'en'));
  putJson(join(stage,'sdk-manifest.json'),{
    schema:1, sourceCommit:commit, nativeVersion, packageVersion:version,
    abiVersion:1, wireVersion:'1.0', nodeApiVersion:8, platform:'win32', architecture:'x64',
    build:{node:process.version,nodeGyp:sourceManifest.devDependencies['node-gyp'],cmake:run('cmake',['--version'],root,true).split('\n')[0].trim()},
    files:records
  });
  mkdirSync(output,{recursive:true});
  const expected='thelabcorner-vectoripc-'+version+'.tgz';
  if(existsSync(join(output,expected))) throw Error('Refusing to overwrite an existing SDK tarball; choose a new output directory');
  const result=JSON.parse(npmRun(['pack','--ignore-scripts','--json','--pack-destination',output,stage],root,true))[0];
  const tarball=join(output,result.filename);
  const packedPaths=result.files.map(x=>x.path).sort();
  const expectedPaths=[...records.map(x=>x.path),'sdk-manifest.json'].sort();
  if(JSON.stringify(packedPaths)!==JSON.stringify(expectedPaths)) {
    rmSync(tarball,{force:true});
    throw Error('Unexpected tarball contents: '+JSON.stringify(packedPaths));
  }
  writeFileSync(tarball+'.sha256',hash(tarball)+'  '+basename(tarball)+'\n');
  console.log('SDK_TARBALL='+tarball);
} finally { rmSync(temp,{recursive:true,force:true}); }
