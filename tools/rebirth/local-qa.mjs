// Explicit owner-local source QA build. Produces a fresh review stage ONLY:
// no signed receipt, key, updater, installer, runtime DLLs or user data.
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {readFileSync as read,writeFileSync as write,mkdirSync,statSync,lstatSync,realpathSync,readdirSync,existsSync,openSync,fstatSync,closeSync} from 'node:fs';
import {join,dirname,resolve,relative,sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {homedir} from 'node:os';
import {checkPE,validBuildId,sourceState,strictEnvironment,pinTools,inspectCrates,buildLocalQaLauncher,verifyChild} from './build.mjs';
import {verifyCompiledShaders,verifyLockBytes,CORE_TOOL_PINS} from './core-build.mjs';
import {expectedShaderInventory} from './release-package.mjs';

const root=fileURLToPath(new URL('../../',import.meta.url));
const target=join(root,'target'),triple='x86_64-pc-windows-msvc';
const prefix='shader-replace/',shadow='191ecaed66eea3b1.compute.dxil';
const sha=b=>createHash('sha256').update(b).digest('hex');
const order=(a,b)=>a<b?-1:a>b?1:0;
const lower64=v=>typeof v==='string'&&/^[0-9a-f]{64}$/.test(v);
const validId=id=>typeof id==='string'&&id.startsWith('qa-')&&validBuildId(id.slice(3));
const insist=(ok,message)=>{if(!ok)throw Error(message)};
const shaderPath=p=>p===prefix+'nvidia-od/'+shadow||
  /^shader-replace\/[0-9a-f]{16}\.(?:compute|pixel|vertex|mesh)\.(?:dxil|views|interface|cbvs|srvs|tsrvs|tuavs)$/.test(p);
const limit=128*1024**2, shaderLimit=16*1024**2, totalLimit=256*1024**2;
function verifyQaExe(b,id){
  insist(Buffer.isBuffer(b)&&b.length<=limit,'Invalid local QA executable bytes');
  checkPE(b);
  const o=b.readUInt32LE(60);
  insist(o+26<=b.length&&b.readUInt16LE(o+6)>0&&b.readUInt16LE(o+20)>=2&&o+24+b.readUInt16LE(o+20)<=b.length&&
    b.readUInt16LE(o+24)===0x20b,'Invalid x64 local QA executable');
  const body=b.toString('latin1');
  insist(body.includes('app.otormund.vodkarebirth;')||body.includes('app.otormund.vodkarebirth'),'Wrong local QA product');
  const markers=[...body.matchAll(/VODKA-REBIRTH-LOCAL-QA:(qa-[0-9a-f]{12}-[0-9]{14});/g)];
  insist(markers.length>0&&markers.every(m=>m[1]===id),'Missing/conflicting exact local QA marker');
  insist(body.includes('VODKA-BUILD-ID:dev;')&&!/VODKA-BUILD-ID:[0-9a-fA-F]{12}-[0-9]{14};/.test(body),
    'Local QA requires dev, not a public release executable');
}
export function makeQaReceipt({id,sourceStateSha256,expectedCoreSha256,core,launcher,shaderPaths,shaders}){
  insist(validId(id)&&lower64(sourceStateSha256)&&lower64(expectedCoreSha256),'Invalid reviewed local QA identity');
  verifyQaExe(core,id);verifyQaExe(launcher,id);
  insist(sha(core)===expectedCoreSha256,'QA core differs from actual source-build hash');
  insist(Array.isArray(shaderPaths)&&shaders instanceof Map&&shaderPaths.length>0&&shaderPaths.length<=4094&&
    shaderPaths.every(shaderPath)&&new Set(shaderPaths).size===shaderPaths.length&&shaderPaths.length===shaders.size&&
    shaderPaths.includes(prefix+shadow)&&shaderPaths.includes(prefix+'nvidia-od/'+shadow)&&shaderPaths.every(p=>shaders.has(p)),
    'Local QA shaders must match the exact source-derived inventory');
  const members=new Map([...shaders,['vodka.exe',core],['vodka-rebirth-launcher.exe',launcher]]);
  let total=0;
  const files=[...members.keys()].sort(order).map(path=>{
    const bytes=members.get(path),shader=path.startsWith(prefix);
    insist(Buffer.isBuffer(bytes)&&bytes.length>0&&bytes.length<=(shader?shaderLimit:limit),'Invalid QA member size: '+path);
    if(path.endsWith('.dxil'))insist(bytes.length>=32&&bytes.subarray(0,4).equals(Buffer.from('DXBC')),'Invalid shader DXIL: '+path);
    total+=bytes.length;insist(total<=totalLimit,'Local QA pair size exceeds bound');
    return {path,size:bytes.length,sha256:sha(bytes)};
  });
  insist(!shaders.get(prefix+shadow).equals(shaders.get(prefix+'nvidia-od/'+shadow)),'Missing distinct NVIDIA OD variant');
  const raw=Buffer.from(JSON.stringify({schema:1,kind:'rebirth-local-qa',qa_id:id,build_id:'dev',source_state_sha256:sourceStateSha256,files})+'\n','ascii');
  insist(raw.length<=512*1024,'Local QA receipt exceeds bound');
  return raw;
}
export function parseQaArgs(argv){
  const [mode,...rest]=argv;
  insist(mode==='build','Select explicit local QA build (stage only)');
  let pnpm;
  while(rest.length){
    const arg=rest.shift();
    if(arg==='--pnpm'&&!pnpm&&rest[0]&&!rest[0].startsWith('--')){pnpm=rest.shift();continue}
    throw Error('Unexpected or duplicate local QA argument: '+arg);
  }
  return {mode,pnpm:pnpm||process.env.REBIRTH_PNPM_JS};
}
function call(exe,args,{env=process.env,display=false}={}){
  const p=spawnSync(exe,args,{cwd:root,env,encoding:'utf8',maxBuffer:60*1024**2,stdio:display?'inherit':'pipe',windowsHide:true,shell:false});
  if(p.error)throw p.error;
  insist(p.status===0,'Local QA command failed: '+exe+' '+args[0]+' ('+p.status+')'+(p.stderr||'').slice(-1500));
  return (p.stdout||'').trimEnd();
}
function plain(path,directory=false){
  const s=lstatSync(path);
  insist(!s.isSymbolicLink()&&(directory?s.isDirectory():s.isFile())&&(!directory?s.nlink===1:true)&&
    resolve(realpathSync(path)).toLowerCase()===resolve(path).toLowerCase(),'Unexpected linked or redirected QA path: '+path);
  return s;
}
function bytes(path,max=limit){
  const s=plain(path);insist(s.size>0&&s.size<=max,'Invalid QA file size: '+path);
  const b=read(path);insist(b.length===s.size,'QA file size changed: '+path);return b;
}
function same(a,b){
  return a.isFile()&&b.isFile()&&!a.isSymbolicLink()&&!b.isSymbolicLink()&&a.dev===b.dev&&a.ino===b.ino&&a.size===b.size&&
    a.nlink===b.nlink&&a.mtimeNs===b.mtimeNs&&a.ctimeNs===b.ctimeNs;
}
export function readCargoArtifact(base,profile,exe,dep){
  const folder=join(base,profile),depFolder=join(folder,'deps');
  for(const d of [base,folder,depFolder])plain(d,true);
  const output=join(folder,exe),alias=join(depFolder,dep);
  for(const p of [output,alias])insist(resolve(realpathSync(p)).toLowerCase()===resolve(p).toLowerCase(),'Redirected Cargo path: '+p);
  const stats=p=>lstatSync(p,{bigint:true});
  const a=stats(output),b=stats(alias);
  insist(same(a,b)&&a.nlink===2n&&a.size>0n&&a.size<=BigInt(limit),'Unexpected Cargo output/deps identity: '+output);
  const h=openSync(output,'r');
  try{
    insist(same(a,fstatSync(h,{bigint:true})),'Cargo output changed before read');
    const raw=read(h);
    insist(BigInt(raw.length)===a.size&&same(a,fstatSync(h,{bigint:true}))&&same(a,stats(output))&&same(a,stats(alias)),
      'Cargo output changed during read');return raw;
  }finally{closeSync(h)}
}
function writeNew(stage,path,b){
  const dest=verifyChild(stage,join(stage,path));mkdirSync(dirname(dest),{recursive:true});plain(dirname(dest),true);write(dest,b,{flag:'wx'});
}
// The actual QA Cargo build uses the pinned SDK DXC and its normal checked,
// locked source/include freshness mechanism. Independently inventory the
// resulting exact source-derived pack, including sidecars and distinct OD.
// Do not remove/recompile the original shared output or installed caches.
function generatedShaders(){
  const dir=join(root,'shaders/replace');plain(dir,true);
  const listed=call('git',['ls-files','--cached','-z','--','shaders/replace']).split('\0').filter(Boolean).sort(order);
  const actual=readdirSync(dir).map(n=>'shaders/replace/'+n).sort(order);
  insist(JSON.stringify(actual)===JSON.stringify(listed),'QA shader source must match tracked exact inventory');
  const tracked=new Map(listed.map(p=>[p,bytes(join(root,p),shaderLimit)]));
  const retired=bytes(join(root,'crates/larp-gpu/src/retired_shaders.rs'),1024*1024).toString('utf8');
  const all=expectedShaderInventory(listed,'const RETIRED: &[&str] = &[];');
  const output=join(target,'shader-replace');plain(output,true);
  const actualNames=[];
  for(const entry of readdirSync(output)){
    if(entry==='nvidia-od'){
      const child=join(output,entry);plain(child,true);
      for(const name of readdirSync(child))actualNames.push(prefix+entry+'/'+name);
    }else actualNames.push(prefix+entry);
  }
  insist(JSON.stringify(actualNames.sort(order))===JSON.stringify(all),'Unexpected generated QA shader output inventory');
  // Match build.rs include freshness rules; this remains a local development
  // build using the existing Cargo/build-script cache, not a clean release.
  let includeTime=0;
  function includeWalk(path){
    plain(path,true);
    for(const entry of readdirSync(path,{withFileTypes:true})){
      const p=join(path,entry.name);
      if(entry.isDirectory())includeWalk(p);
      else if(/\.(?:h|hlsli)$/i.test(entry.name))includeTime=Math.max(includeTime,plain(p).mtimeMs);
    }
  }
  includeWalk(join(root,'shaders'));
  const compiled=new Map(all.map(path=>{
    const name=path.slice(prefix.length), file=join(output,name);
    if(name.endsWith('.dxil')){
      const leaf=name.split('/').at(-1),source=join(dir,leaf.slice(0,-5)+'.hlsl');
      insist(plain(file).mtimeMs>=Math.max(plain(source).mtimeMs,includeTime),'Generated shader older than source/include: '+path);
    }
    return [path,bytes(file,shaderLimit)];
  }));
  const evidence=verifyCompiledShaders(tracked,retired,compiled);
  return {evidence,shaders:new Map(evidence.files.map(f=>[f.path,compiled.get(f.path)]))};
}
function build({pnpm}){
  insist(process.platform==='win32'&&process.arch==='x64','Windows x64 local QA required');
  plain(root,true);plain(target,true);
  const pin=join(root,'launcher/src-tauri/src/updater/update-public-key.hex');plain(pin);
  insist(!read(pin,'utf8').trim(),'Local QA requires blank production trust key');
  insist(/^https:\/\/github\.com\/otormund\/Vodka-Rebirth(?:\.git)?$/.test(call('git',['remote','get-url','origin'])),
    'Local QA source must be the reviewed Rebirth checkout');
  const source=sourceState(),id='qa-'+source.commit.slice(0,12)+'-'+new Date().toISOString().replace(/\D/g,'').slice(0,14);
  insist(validId(id),'Cannot derive canonical local QA ID');
  // The new stage is owned by this invocation; existing directories are not overwritten.
  const stage=join(target,'rebirth-local-'+id);mkdirSync(stage);plain(stage,true);
  const env=strictEnvironment(),tools=pinTools(pnpm,env);
  const sdk=join(env['ProgramFiles(x86)'],'Windows Kits','10','bin','10.0.26100.0','x64');
  const dxc=join(sdk,'dxc.exe');
  for(const [name,pin] of [['dxc.exe','dxcSha256'],['dxcompiler.dll','dxcompilerSha256'],['dxil.dll','dxilSha256']]){
    insist(sha(bytes(join(sdk,name)))===CORE_TOOL_PINS[pin],'Pinned QA DXC tool mismatch: '+name);
  }
  const lock=bytes(join(root,'Cargo.lock'),16*1024**2);verifyLockBytes(lock,lock);
  Object.assign(env,{CARGO_TARGET_DIR:target,VODKA_BUILD_ID:'dev',VODKA_SOURCE_COMMIT:source.commit+(source.dirty?'-dirty':''),
    VODKA_LOCAL_QA_ID:id,VODKA_LOCAL_QA_SOURCE_STATE:source.stateSha256,DXC:dxc});
  const metadata=JSON.parse(call(tools.cargo,['metadata','--locked','--offline','--format-version','1','--filter-platform',triple],{env}));
  inspectCrates(lock.toString('utf8'),metadata.packages,join(env.CARGO_HOME||join(homedir(),'.cargo'),'registry','cache'));
  const unchanged=()=>insist(sourceState().stateSha256===source.stateSha256,'QA source changed during build; no deployable receipt issued');
  unchanged();
  call(tools.cargo,['build','--locked','--offline','--release','-j','3','-p','larp','--bin','vodka-qa','--features','rebirth-local-qa'],{env,display:true});
  unchanged();
  const core=readCargoArtifact(target,'release','vodka-qa.exe','vodka_qa.exe');verifyQaExe(core,id);const coreSha256=sha(core);
  const launcherBuild=buildLocalQaLauncher({pnpm,id,sourceStateSha256:source.stateSha256,coreSha256});
  insist(launcherBuild.localQa?.coreSha256===coreSha256&&launcherBuild.source.stateSha256===source.stateSha256,'Launcher QA build evidence mismatch');
  const launcher=readCargoArtifact(join(root,'launcher/src-tauri/target'),'debug','vodka-rebirth-launcher.exe','vodka_rebirth_launcher.exe');
  insist(sha(launcher)===launcherBuild.binary.sha256,'Launcher changed after QA build');
  unchanged();
  const {evidence,shaders}=generatedShaders();
  unchanged();
  const raw=makeQaReceipt({id,sourceStateSha256:source.stateSha256,expectedCoreSha256:coreSha256,core,launcher,
    shaderPaths:evidence.files.map(f=>f.path),shaders});
  writeNew(stage,'install/vodka.exe',core);
  writeNew(stage,'install/vodka-rebirth-launcher.exe',launcher);
  for(const [path,b] of shaders)writeNew(stage,'install/'+path,b);
  unchanged();
  writeNew(stage,'stage-build.json',JSON.stringify({schema:1,kind:'local-qa-stage-only',id,source,coreSha256,
    launcher:launcherBuild.binary,shaderCount:evidence.count,shaderSha256:evidence.sha256,receiptSha256:sha(raw)},null,2)+'\n');
  // Receipt is published last. Incomplete stage has no deployable receipt.
  writeNew(stage,'local-qa/receipt.json',raw);
  console.log('QA STAGED ONLY: '+relative(root,stage).split(sep).join('/')+' | '+evidence.count+' shader members | receipt '+sha(raw));
}
if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  try{build(parseQaArgs(process.argv.slice(2)))}
  catch(e){console.error('LOCAL QA FAILED: '+e.message);process.exitCode=1}
}