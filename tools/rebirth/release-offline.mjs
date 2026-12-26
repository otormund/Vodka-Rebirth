// Offline packaging of a reviewed, clean PUBLIC Rebirth release checkout.
// No signing key, network, publishing, build or process-launch capability.
import { createHash, createPublicKey, verify } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { closeSync, existsSync, fstatSync, lstatSync, mkdirSync, openSync, readSync,
  readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readPins, releaseBuildId, stateId, validBuildId } from './build.mjs';
import { expectedShaderInventory, makeUnsignedPackageBytes, releaseVersion } from './release-package.mjs';
import { makeUnsignedHelperDescriptor } from './release-signing.mjs';
import { CORE_TOOL_PINS, verifyCoreToolReceipt, verifyLockBytes, requireNeutralCheckoutPath } from './core-build.mjs';

const PRODUCT='app.otormund.vodkarebirth', REPO='otormund/Vodka-Rebirth', TARGET='x86_64-pc-windows-msvc';
const ORIGIN='https://github.com/otormund/Vodka-Rebirth.git';
const LAUNCHER='vodka-rebirth-launcher.exe';
const PIN='launcher/src-tauri/src/updater/update-public-key.hex';
const RETIRED='crates/larp-gpu/src/retired_shaders.rs';
const DOCS={
  LICENSE:'LICENSE','README.md':'README.md','CHANGELOG.md':'CHANGELOG.md',
  'licenses/Archivo-OFL.txt':'crates/larp-overlay/assets/OFL.txt',
  'licenses/D3D12MA-LICENSE.txt':'crates/larp-gpu/d3d12ma/LICENSE.txt',
  'licenses/D3D12MA-NOTICES.txt':'crates/larp-gpu/d3d12ma/NOTICES.txt',
  'licenses/NIS-LICENSE.txt':'crates/larp-gpu/src/nis/LICENSE.txt',
  'licenses/VI-Ultrawide-CREDITS.txt':'crates/larp-ultrawide/CREDITS.txt',
};
const LAUNCHER_LOCKS=['launcher/pnpm-lock.yaml','launcher/src-tauri/Cargo.lock','launcher/pnpm-workspace.yaml'];
const RECORD_LIMIT=512*1024, MEMBER_LIMIT=128*1024*1024, SHADER_LIMIT=16*1024*1024;
const LAUNCHER_TOOL_FIELDS=['target','cargo','rustc','msvc','windowsSdkPresent','installedLinkSha256','installedRcSha256',
  'node','nodeSha256','pnpm','pnpmBundleSha256'];
const SHARED_TOOLS=['target','node','nodeSha256','cargo','rustc','msvc','windowsSdkPresent','installedLinkSha256','installedRcSha256'];
const CHECKS=['bootstrap','update','recovery','receipt','health'];
const PROTOCOL_MARKER='VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:1;';
const ENTRY_MARKER='VODKA-REBIRTH-BOOTSTRAP-ENTRY:1;';
const preparedReleases=new WeakMap();
const fail=(ok,msg)=>{if(!ok)throw Error(msg);};
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
const sort=(a,b)=>a<b?-1:a>b?1:0;
const json=value=>Buffer.from(JSON.stringify(value,null,2)+'\n','utf8');
const hashOk=value=>typeof value==='string'&&value.length===64&&/^[0-9a-f]{64}$/.test(value);
const integer=(n,min=0,max=Number.MAX_SAFE_INTEGER)=>Number.isSafeInteger(n)&&n>=min&&n<=max;
const samePath=(a,b)=>process.platform==='win32'?resolve(a).toLowerCase()===resolve(b).toLowerCase():resolve(a)===resolve(b);
const sameJson=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
const text=bytes=>new TextDecoder('utf-8',{fatal:true}).decode(bytes);
const fields=(obj,expected,where)=>{
  fail(obj&&typeof obj==='object'&&!Array.isArray(obj)&&sameJson(Object.keys(obj).sort(sort),[...expected].sort(sort)), 'Unexpected '+where+' fields');
};
const digestRecord=(path,bytes)=>({path,bytes:bytes.length,sha256:sha(bytes)});
const normalized=bytes=>Buffer.from(text(bytes).replace(/\r\n/g,'\n'),'utf8');

function localAbsolute(path) {
  fail(typeof path==='string'&&isAbsolute(path)&&!path.includes('\0'),'Expected an absolute local path');
  if(process.platform==='win32') {
    fail(/^[A-Za-z]:[\\/]/.test(path),'Expected an ordinary local drive path');
    for(const part of path.slice(3).split(/[\\/]/)) {
      fail(part!=='.'&&part!=='..'&&!/[ .]$|[:~\x00-\x1f]/.test(part),'Ambiguous local path component');
    }
  } else fail(!path.split('/').some(p=>p==='.'||p==='..'),'Ambiguous local path component');
  return resolve(path);
}
function contains(parent,child) {
  if(samePath(parent,child))return true;
  const rel=relative(resolve(parent),resolve(child));
  return rel!==''&&!isAbsolute(rel)&&rel!=='..'&&!rel.startsWith('..'+sep);
}
function independent(a,b){fail(!contains(a,b)&&!contains(b,a),'Release staging/output must be isolated outside the checkout and each other (no overlap)');}
function plainPath(path,expectDirectory,pinnedSystemTool=false) {
  const full=localAbsolute(path);
  for(let p=full;;p=dirname(p)){
    const info=lstatSync(p,{bigint:true});
    fail(!info.isSymbolicLink()&&samePath(realpathSync.native(p),p),'Linked or redirected release path');
    if(p!==full||expectDirectory)fail(info.isDirectory(),'Expected a plain release directory');
    else fail(info.isFile()&&(pinnedSystemTool?info.nlink>=1n:info.nlink===1n),'Expected a plain singly-linked release file');
    if(dirname(p)===p)break;
  }
  return full;
}
function identity(a,b){return a.dev===b.dev&&a.ino===b.ino&&a.size===b.size&&a.nlink===b.nlink&&a.mtimeNs===b.mtimeNs&&a.ctimeNs===b.ctimeNs;}
function readPlain(path,max,pinnedSystemTool=false) {
  const full=plainPath(path,false,pinnedSystemTool);
  const before=lstatSync(full,{bigint:true});
  fail(before.size>0n&&before.size<=BigInt(max),'Invalid release member size');
  const fd=openSync(full,'r');
  try{
    const opened=fstatSync(fd,{bigint:true});
    fail(opened.isFile()&&(pinnedSystemTool?opened.nlink>=1n:opened.nlink===1n)&&identity(before,opened),'Release file changed before reading');
    const bytes=Buffer.alloc(Number(opened.size));
    let pos=0;
    while(pos<bytes.length){const got=readSync(fd,bytes,pos,bytes.length-pos,pos);fail(got>0,'Short release member read');pos+=got;}
    fail(readSync(fd,Buffer.alloc(1),0,1,pos)===0,'Release file grew during reading');
    fail(identity(opened,fstatSync(fd,{bigint:true}))&&identity(opened,lstatSync(plainPath(full,false,pinnedSystemTool),{bigint:true})),'Release member changed during read');
    return bytes;
  }finally{closeSync(fd);}
}
function exactNames(dir,names) {
  plainPath(dir,true);
  const actual=readdirSync(dir).sort(sort);
  fail(sameJson(actual,[...names].sort(sort)),'Unexpected or missing release staging inventory');
}
function parseRecord(raw,where){
  let value;
  try{value=JSON.parse(text(raw));}catch{throw Error('Invalid '+where+' JSON');}
  // All reviewed build/review records are generated as exact UTF-8 pretty
  // JSON. Reject duplicate-key or ambiguous inputs by round-trip equality.
  fail(raw.equals(json(value)),'Noncanonical or duplicate-key '+where+' JSON');
  return value;
}
function aggregate(entries,prefix=''){
  const hash=createHash('sha256');
  for(const [name,bytes] of [...entries].sort(([a],[b])=>sort(a,b)))hash.update(name.slice(prefix.length),'utf8').update(Buffer.from([0])).update(Buffer.from(sha(bytes),'hex'));
  return hash.digest('hex');
}
let pinnedGit;
function gitPath(){
  if(!pinnedGit){
    fail(process.platform==='win32'&&isAbsolute(process.env.ProgramFiles||''),'Pinned local Git for Windows required');
    const exe=join(process.env.ProgramFiles,'Git','ucrt64','bin','git.exe');
    // Installed Git for Windows shares the same pinned executable via
    // OS-installed hardlinks (observed four links). This exception applies
    // only to the exact Program Files tool, never a release stage member.
    fail(sha(readPlain(exe,16*1024*1024,true))===CORE_TOOL_PINS.gitSha256,'Pinned Git executable mismatch');
    pinnedGit=exe;
  }
  return pinnedGit;
}
function gitEnv(exe){
  const system=process.env.SystemRoot||process.env.SYSTEMROOT;
  fail(isAbsolute(system||''),'Missing Windows system root');
  return {SYSTEMROOT:system,WINDIR:system,PATH:[dirname(exe),join(system,'System32')].join(';'),
    GIT_OPTIONAL_LOCKS:'0',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'NUL',GIT_TERMINAL_PROMPT:'0'};
}
function gitResult(root,args,max=16*1024*1024,input){
  const exe=gitPath();
  return spawnSync(exe,['--no-replace-objects','-c','core.fsmonitor=false',...args],
    {cwd:root,env:gitEnv(exe),windowsHide:true,shell:false,encoding:'buffer',maxBuffer:max,input});
}
function git(root,args,max=16*1024*1024,input) {
  const result=gitResult(root,args,max,input);
  fail(result.status===0&&!result.error,'Local Git release inspection failed: '+args[0]);
  return result.stdout;
}
function gitText(root,args){return text(git(root,args)).trim();}
const FRONTEND_ROOTS=['launcher/package.json','launcher/pnpm-lock.yaml','launcher/pnpm-workspace.yaml','launcher/index.html','launcher/tsconfig.json'];
function frontendEvidence(root,tracked){
  const paths=[...tracked.keys()].filter(p=>FRONTEND_ROOTS.includes(p)||p.startsWith('launcher/src/')||p.startsWith('launcher/public/')).sort(sort);
  fail(FRONTEND_ROOTS.every(p=>paths.includes(p)),'Missing tracked launcher frontend root inputs');
  const directoryNames=new Map();
  for(const path of paths){
    fail(path.startsWith('launcher/'), 'Unexpected frontend source path');
    const parts=path.split('/');
    for(let i=2;i<parts.length;i++){
      const directory=parts.slice(0,i).join('/');
      if(!directoryNames.has(directory))directoryNames.set(directory,new Set());
      directoryNames.get(directory).add(parts[i]);
    }
  }
  // Use the exact same byte snapshots as build.mjs frontendInputs without
  // invoking another PATH-resolved Git or accepting any ignored/unlisted input.
  fail(directoryNames.has('launcher/src')&&directoryNames.has('launcher/public'),'Missing tracked frontend directories');
  for(const [dir,names] of directoryNames)exactNames(join(root,dir),names);
  const pairs=paths.map(path=>[path.slice('launcher/'.length),sha(readPlain(join(root,path),16*1024*1024))]);
  return {count:pairs.length,sha256:stateId(pairs)};
}
function snapshotDigest(root,tracked){
  const entries=[...tracked].sort(([a],[b])=>sort(a,b));
  fail(entries.length>0&&entries.length<=4096,'Invalid public source snapshot inventory');
  const data=git(root,['cat-file','--batch'],256*1024*1024,Buffer.from(entries.map(([,x])=>x.oid).join('\n')+'\n'));
  let offset=0;const pairs=[];
  for(const [path,item] of entries){
    const end=data.indexOf(10,offset);
    fail(end>offset&&end-offset<128,'Invalid Git blob batch receipt');
    const match=text(data.subarray(offset,end)).match(/^([0-9a-f]{40,64}) blob ([0-9]+)$/);
    fail(match&&match[1]===item.oid,'Git blob batch identity changed');
    const size=Number(match[2]),last=end+1+size;
    fail(integer(size,0,16*1024*1024)&&last<data.length&&data[last]===10,'Git blob batch length exceeds snapshot limit');
    pairs.push([path,sha(data.subarray(end+1,last))]);
    offset=last+1;
  }
  fail(offset===data.length,'Extra Git blob batch output');
  return {count:pairs.length,sha256:stateId(pairs)};
}
function loadSource(checkout,tag,buildId){
  pinnedGit=undefined;
  const root=plainPath(checkout,true);
  fail(samePath(gitText(root,['rev-parse','--show-toplevel']),root),'Expected exact public checkout root');
  fail(gitText(root,['remote','get-url','origin'])===ORIGIN,'Unexpected Rebirth repository origin');
  fail(git(root,['status','--porcelain=v1','--untracked-files=all','-z']).length===0,'Release requires a clean committed public checkout');
  const commit=gitText(root,['rev-parse','HEAD']),tree=gitText(root,['rev-parse','HEAD^{tree}']);
  const tracked=new Map();
  for(const row of text(git(root,['ls-tree','-r','-z',commit])).split('\0').filter(Boolean)){
    const match=row.match(/^(100644|100755) blob ([0-9a-f]{40,64})\t(.+)$/);
    fail(match&&match[0]===row&&!tracked.has(match[3]),'Unexpected tracked public checkout entry');
    tracked.set(match[3],{mode:match[1],oid:match[2]});
  }
  fail(![...tracked.keys()].some(path=>path==='REBIRTH.md'||path.startsWith('docs/rebirth/')),'Private development documentation remains in the public checkout');
  const blob=path=>{
    fail(['100644','100755'].includes(tracked.get(path)?.mode),'Missing or linked committed release source: '+path);
    return git(root,['cat-file','blob',commit+':'+path]);
  };
  const pinText=text(blob(PIN)),pin=pinText.replace(/\r?\n$/,'');
  const source={commit,dirty:false,stateSha256:stateId({commit,status:'',diff:sha(''),untracked:[]})};
  releaseBuildId('release',buildId,source,pinText);
  const [a,b,c]=releaseVersion(tag),version=[a,b,c].join('.');
  const launcherPkg=JSON.parse(text(blob('launcher/package.json')));
  const tauri=JSON.parse(text(blob('launcher/src-tauri/tauri.conf.json')));
  const cargo=text(blob('launcher/src-tauri/Cargo.toml'));
  const section=cargo.match(/^\[package\]\s*\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/m);
  fail(launcherPkg.name==='vodka-rebirth-launcher'&&launcherPkg.version===version&&tauri.identifier===PRODUCT&&tauri.version===version
    && section&&new RegExp('^version\\s*=\\s*"'+version.replace(/\./g,'\\.')+'"\\s*$','m').test(section[1]),'Release tag differs from launcher source version');
  const tagRef=gitResult(root,['show-ref','--verify','--quiet','refs/tags/'+tag]);
  fail(!tagRef.error&&(tagRef.status===0||tagRef.status===1),'Cannot inspect local release tag');
  if(tagRef.status===0)fail(gitText(root,['rev-parse',tag+'^{commit}'])===commit,'Existing release tag points at another commit');
  const shaderSources=[...tracked.keys()].filter(path=>path.startsWith('shaders/replace/'));
  fail(shaderSources.every(path=>['100644','100755'].includes(tracked.get(path)?.mode)),'Linked tracked shader source');
  const retiredSource=text(blob(RETIRED));
  const shaders=expectedShaderInventory(shaderSources,retiredSource);
  const docs=Object.entries(DOCS).map(([path,src])=>[path,blob(src)]);
  const coreLockPath=join(root,'Cargo.lock');
  const coreLock=readPlain(coreLockPath,16*1024*1024);
  const committedCoreLock=blob('Cargo.lock');
  const verifiedCoreLock=verifyLockBytes(committedCoreLock,coreLock);
  const locks=Object.fromEntries(LAUNCHER_LOCKS.map(path=>{
    const bytes=readPlain(join(root,path),16*1024*1024);
    fail(normalized(bytes).equals(normalized(blob(path))),'Launcher lock differs from committed source');
    return [path,bytes];
  }));
  const frontend=frontendEvidence(root,tracked);
  return {root,commit,tree,source,snapshot:snapshotDigest(root,tracked),publicPin:pin,publicPinSha256:sha(Buffer.from(pin,'hex')),docs,shaderSources,retiredSource,shaders,
    blob,coreLock:verifiedCoreLock,launcherLocks:readPins(locks),
    frontend};
}
function validateStage(stage,source,buildId,reviewRequired) {
  const root=plainPath(stage,true);
  independent(source.root,root);
  fail(basename(root)==='rebirth-release-stage-'+buildId,'Expected isolated reviewed stage named for the exact build ID');
  fail(!root.toLowerCase().split(/[\\/]/).includes(PRODUCT),'Do not use a Rebirth installed user-data directory as release staging');
  exactNames(root,['vodka.exe',LAUNCHER,'shader-replace','core-build.json','launcher-build.json','worker-validation.json',...(reviewRequired?['release-review.json']:[])]);
  const expectedBase=['nvidia-od',...source.shaders.filter(p=>!p.startsWith('shader-replace/nvidia-od/')).map(p=>p.slice('shader-replace/'.length))];
  exactNames(join(root,'shader-replace'),expectedBase);
  exactNames(join(root,'shader-replace/nvidia-od'),source.shaders.filter(p=>p.startsWith('shader-replace/nvidia-od/')).map(p=>p.slice('shader-replace/nvidia-od/'.length)));
  return root;
}
function readStage(stage,source){
  const payload=new Map();
  let total=0;
  for(const path of ['vodka.exe',LAUNCHER,...source.shaders]){
    const shader=path.startsWith('shader-replace/');
    const bytes=readPlain(join(stage,path),shader?SHADER_LIMIT:MEMBER_LIMIT);
    total+=bytes.length;fail(total<=256*1024*1024,'Expanded release stage exceeds size limit');
    if(shader&&path.endsWith('.dxil'))fail(bytes.length>=32&&bytes.subarray(0,4).equals(Buffer.from('DXBC')),'Invalid staged DXIL container');
    if(shader&&!path.endsWith('.dxil')) {
      fail(bytes.equals(source.blob(path.replace('shader-replace/','shaders/replace/'))),'Staged shader declaration differs from committed source');
    }
    payload.set(path,bytes);
  }
  return payload;
}
function exactSource(receipt,source,where){
  fields(receipt,['commit','dirty','stateSha256'],where+' source');
  fail(receipt.commit===source.commit&&receipt.dirty===false&&receipt.stateSha256===source.source.stateSha256,where+' is not from the same clean source commit');
}
function checkCommonTools(tools,where){
  fail(tools.target===TARGET&&typeof tools.cargo==='string'&&/^cargo 1\.98\.1 \(797e8a9bc /.test(tools.cargo)
    && typeof tools.rustc==='string'&&tools.rustc.includes('commit-hash: 48a229ceaefd4985c50990b14116b6d856af0985')&&tools.rustc.includes('host: '+TARGET)
    && tools.msvc==='14.44.35207'&&tools.windowsSdkPresent==='10.0.26100.0'
    && hashOk(tools.installedLinkSha256)&&hashOk(tools.installedRcSha256),'Unexpected '+where+' toolchain receipt');
}
function checkArtifact(record,pathPattern,bytes,where){
  fields(record,['path','bytes','sha256'],where+' artifact');
  fail(typeof record.path==='string'&&pathPattern.test(record.path)&&integer(record.bytes,1,MEMBER_LIMIT)
    &&record.bytes===bytes.length&&hashOk(record.sha256)&&record.sha256===sha(bytes),where+' artifact path/hash/size differs from reviewed staged binary');
}
function validateCore(core,source,payload,buildId){
  fields(core,['schema','product','mode','buildId','cleanNativeTarget','source','publicPinSha256','tools','locks','snapshot','crates','binary','shaders'],'core build receipt');
  fail(core.schema===1&&core.product==='Vodka Rebirth Core'&&core.mode==='release'&&core.buildId===buildId&&core.cleanNativeTarget===true
    &&core.publicPinSha256===source.publicPinSha256,'Invalid clean core Release receipt or public key');
  exactSource(core.source,source,'Core build');
  verifyCoreToolReceipt(core.tools);
  fields(core.locks,['Cargo.lock'],'core locks');fields(core.locks['Cargo.lock'],['sha256','lfSha256'],'core lock');
  fail(sameJson(core.locks['Cargo.lock'],source.coreLock),'Core dependency lock receipt differs from checkout');
  const binaryPattern=/^target\/rebirth-clean-release-([A-Za-z0-9_-]+)\/x86_64-pc-windows-msvc\/release\/vodka\.exe$/;
  checkArtifact(core.binary,binaryPattern,payload.get('vodka.exe'),'Core');
  fields(core.shaders,['path','count','sha256','files'],'core shader output');
  const base='target/rebirth-clean-release-'+core.binary.path.match(binaryPattern)[1];
  fields(core.snapshot,['path','count','sha256'],'core source snapshot');
  fail(core.snapshot.path===base+'/snapshot'&&core.snapshot.count===source.snapshot.count&&core.snapshot.sha256===source.snapshot.sha256,
    'Core source snapshot evidence differs from exact committed repository blobs');
  fields(core.crates,['locked','verified','nativePackages','absentOutsideNativeGraph','archivesSha256'],'core Rust dependency receipt');
  const crates=core.crates;
  fail(integer(crates.locked,1)&&integer(crates.verified,1,crates.locked)&&integer(crates.nativePackages,1,crates.verified)
    && Array.isArray(crates.absentOutsideNativeGraph)&&crates.absentOutsideNativeGraph.length===crates.locked-crates.verified
    && crates.absentOutsideNativeGraph.every(s=>typeof s==='string'&&s.length>0)&&new Set(crates.absentOutsideNativeGraph).size===crates.absentOutsideNativeGraph.length
    && hashOk(crates.archivesSha256),'Incomplete reviewed core dependency receipt');
  fail(core.shaders.path===base+'/shader-replace'&&core.shaders.count===source.shaders.length&&hashOk(core.shaders.sha256),
    'Core shader receipt differs from exact expected fresh pack inventory');
  const actual=source.shaders.map(path=>digestRecord(path,payload.get(path)));
  fail(Array.isArray(core.shaders.files)&&sameJson(core.shaders.files,actual),'Core shader member receipt differs from staged exact inventory');
  // The fresh core build receipt records the exact compiled release pack.
  // The historical launcher digest describes a legacy upstream pack, not
  // an authorization or cache key for newly built signed releases.
  const observed=aggregate(source.shaders.map(path=>[path,payload.get(path)]),'shader-replace/');
  fail(observed===core.shaders.sha256,'Compiled shader aggregate differs from reviewed core receipt');
  return observed;
}
function validateLauncher(launcher,core,source,payload,buildId){
  fields(launcher,['schema','product','mode','buildId','cleanNativeTarget','source','tools','locks','crates','cargoProfile','frontend','binary'],'launcher build receipt');
  fail(launcher.schema===1&&launcher.product==='Vodka Rebirth Launcher'&&launcher.mode==='release'&&launcher.buildId===buildId&&launcher.cleanNativeTarget===true,
    'Invalid clean launcher Release receipt');
  exactSource(launcher.source,source,'Launcher build');
  fields(launcher.tools,LAUNCHER_TOOL_FIELDS,'launcher tools');checkCommonTools(launcher.tools,'launcher');
  fail(launcher.tools.node==='v26.5.0'&&launcher.tools.pnpm==='11.21.0'&&hashOk(launcher.tools.nodeSha256)
    && launcher.tools.pnpmBundleSha256==='293dcced3c77f5a633352076fe4c9a768e60c6992ed58bc695b465f839fe9615'
    && SHARED_TOOLS.every(name=>launcher.tools[name]===core.tools[name]),'Launcher toolchain differs from reviewed paired core');
  fields(launcher.locks,LAUNCHER_LOCKS,'launcher locks');
  fail(LAUNCHER_LOCKS.every(name=>sameJson(launcher.locks[name],source.launcherLocks[name])),'Launcher lock receipt differs from checkout');
  fields(launcher.crates,['locked','verified','nativePackages','absentOutsideNativeGraph'],'launcher Rust dependency receipt');
  const crates=launcher.crates;
  fail(integer(crates.locked,1)&&integer(crates.verified,1,crates.locked)&&integer(crates.nativePackages,1,crates.verified)
    && Array.isArray(crates.absentOutsideNativeGraph)&&crates.absentOutsideNativeGraph.length===crates.locked-crates.verified
    && crates.absentOutsideNativeGraph.every(s=>typeof s==='string'&&s.length>0)&&new Set(crates.absentOutsideNativeGraph).size===crates.absentOutsideNativeGraph.length,
    'Incomplete launcher dependency receipt');
  fields(launcher.cargoProfile,['devDebug','testDebug','release'],'launcher Cargo profile');
  fail(launcher.cargoProfile.devDebug===0&&launcher.cargoProfile.testDebug===0&&launcher.cargoProfile.release==='Cargo release defaults','Unexpected launcher Release profile');
  fields(launcher.frontend,['lockEntries','installedCount','inputCount','inputSha256','install','dist'],'launcher frontend receipt');
  fields(launcher.frontend.dist,['count','sha256'],'launcher frontend distribution');
  const front=launcher.frontend;
  fail(integer(front.lockEntries,1)&&integer(front.installedCount,1)&&front.inputCount===source.frontend.count&&front.inputSha256===source.frontend.sha256
    && front.install==='fresh, offline, frozen, lifecycle scripts disabled'&&integer(front.dist.count,1)&&hashOk(front.dist.sha256),'Launcher frontend provenance differs from clean checked-out inputs');
  checkArtifact(launcher.binary,/^launcher\/src-tauri\/target\/rebirth-clean-release-[A-Za-z0-9_-]+\/release\/vodka-rebirth-launcher\.exe$/,payload.get(LAUNCHER),'Launcher');
}
function expectedReview(worker,raw,source,payload,tag,buildId){
  fields(worker,['schema','kind','source_commit','source_tree','build_id','launcher_sha256','scope','result','checks'],'worker validation');
  fields(worker.checks,CHECKS,'worker readiness check');
  fail(worker.schema===1&&worker.kind==='rebirth-worker-offline-validation'&&worker.source_commit===source.commit
    &&worker.source_tree===source.tree&&worker.build_id===buildId&&worker.launcher_sha256===sha(payload.get(LAUNCHER))
    &&worker.scope==='synthetic-fixtures'&&worker.result==='passed'&&CHECKS.every(name=>worker.checks[name]===true),
    'Missing reviewed offline worker/bootstrap readiness evidence');
  const expected={
    schema:1,kind:'rebirth-release-review',product:PRODUCT,repository:REPO,target:TARGET,tag,build_id:buildId,
    source_commit:source.commit,source_tree:source.tree,public_pin_sha256:source.publicPinSha256,
    core_receipt_sha256:sha(raw.core),launcher_receipt_sha256:sha(raw.launcher),worker_evidence_sha256:sha(raw.worker),
    payload_sha256:aggregate(payload),
  };
  return expected;
}

export function parseOfflineArgs(argv){
  const [mode,...args]=argv;
  fail(['review-plan','preflight','package'].includes(mode),'Use review-plan, preflight or package (unsigned); signing and publication are not available');
  const keys={'--tag':'tag','--build-id':'buildId','--stage':'stage','--review-sha256':'reviewSha256','--out':'out'};
  const parsed={mode};
  while(args.length){
    const arg=args.shift(),name=keys[arg],value=args.shift();
    fail(name&&!(name in parsed)&&typeof value==='string'&&!value.startsWith('--'),'Unknown, duplicate or incomplete release argument');
    parsed[name]=value;
  }
  releaseVersion(parsed.tag);
  fail(validBuildId(parsed.buildId)&&typeof parsed.stage==='string','Explicit build ID and isolated stage required');
  fail(mode==='review-plan'?parsed.reviewSha256===undefined:hashOk(parsed.reviewSha256),'Preflight/package require independently reviewed SHA-256; review-plan does not');
  parsed.stage=localAbsolute(parsed.stage);
  fail(mode==='package'?typeof parsed.out==='string':parsed.out===undefined,'Only package requires an explicit new unsigned output directory');
  if(parsed.out)parsed.out=localAbsolute(parsed.out);
  return parsed;
}

function evaluateStage({checkout,stage,tag,buildId,reviewSha256},reviewRequired){
  releaseVersion(tag);
  const source=loadSource(checkout,tag,buildId);
  const dir=validateStage(stage,source,buildId,reviewRequired);
  const raw={core:readPlain(join(dir,'core-build.json'),RECORD_LIMIT),
    launcher:readPlain(join(dir,'launcher-build.json'),RECORD_LIMIT),
    worker:readPlain(join(dir,'worker-validation.json'),RECORD_LIMIT)};
  if(reviewRequired){
    raw.review=readPlain(join(dir,'release-review.json'),RECORD_LIMIT);
    fail(sha(raw.review)===reviewSha256,'Explicit review digest does not match staged review bytes');
  }
  const core=parseRecord(raw.core,'core build receipt'),launcher=parseRecord(raw.launcher,'launcher build receipt'),
    worker=parseRecord(raw.worker,'worker evidence');
  const payload=readStage(dir,source);
  const review=expectedReview(worker,raw,source,payload,tag,buildId);
  if(reviewRequired){
    const observed=parseRecord(raw.review,'release review');
    fields(observed,Object.keys(review),'release review');
    fail(Object.keys(review).every(name=>observed[name]===review[name]),'Reviewed source, receipt or stage payload digest differs');
  }
  const shaderPackSha256=validateCore(core,source,payload,buildId);validateLauncher(launcher,core,source,payload,buildId);
  const helper=payload.get(LAUNCHER);
  const entries=[...helper.toString('latin1').matchAll(/VODKA-REBIRTH-BOOTSTRAP-ENTRY:([0-9]+);/g)].map(m=>m[1]);
  fail(helper.includes(Buffer.from(PROTOCOL_MARKER))&&helper.includes(Buffer.from(ENTRY_MARKER))&&entries.every(n=>n==='1'),
    'Reviewed release launcher has no actual bootstrap/worker entry marker; no package issued');
  const {zip,manifest}=makeUnsignedPackageBytes({tag,buildId,files:[...payload,...source.docs],trackedShaderPaths:source.shaderSources,
    retiredSource:source.retiredSource,shaderPackSha256});
  const descriptor=makeUnsignedHelperDescriptor({tag,buildId,helperBytes:helper});
  const assets=new Map([['vodka-rebirth-win64.zip',zip],['rebirth-update.json',manifest],
    ['vodka-rebirth-bootstrap.exe',helper],['rebirth-bootstrap.json',descriptor]]);
  validateStage(dir,source,buildId,reviewRequired);
  fail(sha(readPlain(gitPath(),16*1024*1024,true))===CORE_TOOL_PINS.gitSha256,'Pinned Git executable changed during preflight');
  fail(gitText(source.root,['rev-parse','HEAD'])===source.commit
    &&git(source.root,['status','--porcelain=v1','--untracked-files=all','-z']).length===0,'Source changed or became dirty during preflight');
  return {source,dir,review,assets};
}

/** Generate a proposed review without granting approval or writing a file. */
export function planReview({checkout,stage,tag,buildId}){
  const evaluated=evaluateStage({checkout,stage,tag,buildId},false);
  const raw=json(evaluated.review);
  return {raw,reviewSha256:sha(raw)};
}

/** Read-only on the actual checkout/stage; synthetic tests pass fixture roots. */
export function preflightRelease({checkout,stage,tag,buildId,reviewSha256}){
  fail(hashOk(reviewSha256),'Explicit reviewed receipt SHA-256 required');
  const {source,dir,review,assets}=evaluateStage({checkout,stage,tag,buildId,reviewSha256},true);
  const summary={schema:1,kind:'rebirth-unsigned-candidate',product:PRODUCT,repository:REPO,target:TARGET,
    tag,build_id:buildId,source_commit:source.commit,source_tree:source.tree,public_pin_sha256:source.publicPinSha256,
    review_sha256:reviewSha256,worker_evidence_sha256:review.worker_evidence_sha256,signatures_present:false,release_ready:false,
    assets:[...assets].sort(([a],[b])=>sort(a,b)).map(([path,bytes])=>digestRecord(path,bytes))};
  const result=Object.freeze({summary:Object.freeze(summary)});
  preparedReleases.set(result,{opts:{checkout:source.root,stage:dir,tag,buildId,reviewSha256},summary:json(summary),publicPin:source.publicPin,assets});
  return result;
}

/** Exclusive unsigned asset output. Never signs, overwrites or publishes. */
export function writeUnsignedCandidate(prepared,out){
  const proof=preparedReleases.get(prepared);
  fail(proof,'Expected a verified preflight result');
  const output=localAbsolute(out);
  independent(output,proof.opts.checkout);independent(output,proof.opts.stage);
  fail(basename(output)==='rebirth-release-unsigned-'+proof.opts.buildId,'Output must name the reviewed exact build ID');
  fail(!output.toLowerCase().split(/[\\/]/).includes(PRODUCT),'Never stage inside the Rebirth user install');
  plainPath(dirname(output),true);
  fail(!existsSync(output),'Unsigned output must be an exclusive new directory');
  // Re-observe the complete approved source and isolated stage immediately
  // before the write. Never package an edited receipt or stale binary.
  const refreshed=preflightRelease(proof.opts),fresh=preparedReleases.get(refreshed);
  fail(fresh.summary.equals(proof.summary),'Verified unsigned candidate changed since preflight');
  mkdirSync(output,{recursive:false});
  plainPath(output,true);
  const assetsDir=join(output,'assets');
  mkdirSync(assetsDir,{recursive:false});
  for(const [name,bytes] of fresh.assets){
    plainPath(assetsDir,true);
    writeFileSync(join(assetsDir,name),bytes,{flag:'wx'});
  }
  exactNames(assetsDir,[...fresh.assets.keys()]);
  for(const [name,bytes] of fresh.assets)fail(sha(readPlain(join(assetsDir,name),256*1024*1024))===sha(bytes),'Unsigned output verification failed');
  // Completion evidence written last. A failed run may leave a partial
  // exclusive candidate directory; never delete or reuse it automatically.
  writeFileSync(join(output,'candidate.json'),fresh.summary,{flag:'wx'});
  return refreshed.summary;
}


/** Revalidate the unsigned completion evidence and the four literal assets
 * against a freshly recomputed, independently reviewed source/stage. A
 * WeakMap-issued proof binds the exact public pin and the canonical bytes,
 * rather than trusting candidate.json or editable asset names alone. */
const signingCandidates=new WeakMap();
function safeReleaseExternal(path){
  fail(!path.toLowerCase().split(/[\\/]/).includes(PRODUCT),'Never sign inside the Rebirth user install');
}
function outputAbsent(output) {
  plainPath(dirname(output),true);
  fail(!lstatSync(output,{throwIfNoEntry:false}),'Signed output must be an exclusive new directory');
}
export function prepareSigningCandidate({checkout,stage,tag,buildId,reviewSha256,candidate,out}) {
  const prepared=preflightRelease({checkout,stage,tag,buildId,reviewSha256});
  const original=preparedReleases.get(prepared);
  const unsigned=plainPath(candidate,true), output=localAbsolute(out);
  fail(basename(unsigned)==='rebirth-release-unsigned-'+buildId,'Expected exact unsigned candidate directory');
  fail(basename(output)==='rebirth-release-signed-'+buildId,'Signed output must name the reviewed exact build ID');
  for(const path of [original.opts.checkout,original.opts.stage,unsigned]){
    independent(path,output);
  }
  independent(unsigned,original.opts.checkout);independent(unsigned,original.opts.stage);
  safeReleaseExternal(unsigned);safeReleaseExternal(output);
  outputAbsent(output);
  const assetDir=join(unsigned,'assets');
  exactNames(unsigned,['assets','candidate.json']);
  exactNames(assetDir,[...original.assets.keys()]);
  fail(readPlain(join(unsigned,'candidate.json'),RECORD_LIMIT).equals(original.summary),
    'Unsigned candidate record differs from the reviewed release bytes');
  for(const [name,bytes] of original.assets){
    let observed;
    try {observed=readPlain(join(assetDir,name),bytes.length);}
    catch {throw Error('Unsigned candidate asset is unsafe, unreadable or differs in size: '+name);}
    fail(observed.equals(bytes),'Unsigned candidate asset differs from the reviewed release: '+name);
  }
  // Refuse added/replaced inventory even if the observed expected bytes were valid.
  exactNames(assetDir,[...original.assets.keys()]);exactNames(unsigned,['assets','candidate.json']);
  const result=Object.freeze({
    publicPin:original.publicPin,
    manifest:Buffer.from(original.assets.get('rebirth-update.json')),
    bootstrap:Buffer.from(original.assets.get('rebirth-bootstrap.json')),
  });
  signingCandidates.set(result,{
    opts:{...original.opts,candidate:unsigned,out:output},
    summary:original.summary,publicPin:original.publicPin,assets:original.assets,info:prepared.summary,
  });
  return result;
}

/** Open only a protected key selected by the owner, never a repository,
 * output, staging, installed profile or log path. Errors deliberately avoid
 * echoing the private key's location, including filesystem exceptions. */
export function readCandidateSigningKey(prepared,keyFile){
  const proof=signingCandidates.get(prepared);
  fail(proof,'Expected a revalidated signing candidate');
  try {
    const path=plainPath(keyFile,false);
    for(const root of [proof.opts.checkout,proof.opts.stage,proof.opts.candidate,proof.opts.out])independent(path,root);
    safeReleaseExternal(path);
    const parts=path.toLowerCase().split(/[\\/]/);
    fail(!parts.some(p=>p==='logs'||p==='log'||p==='target'||p.startsWith('rebirth-release-')),
      'Encrypted key must stay outside log, build and release staging directories');
    fail(parts.at(-1).endsWith('.pem'),'Expected an encrypted PKCS#8 PEM key file');
    // Also reject unrelated repositories/worktrees and bare repository roots.
    const present=p=>!!lstatSync(p,{throwIfNoEntry:false});
    for(let dir=dirname(path);;dir=dirname(dir)){
      fail(!present(join(dir,'.git'))&&!(present(join(dir,'HEAD'))&&present(join(dir,'objects'))&&present(join(dir,'refs'))),
        'Encrypted key must stay outside every Git repository');
      if(dirname(dir)===dir)break;
    }
    return readPlain(path,32*1024);
  } catch(error){
    if(error?.code)throw Error('Could not safely read the protected encrypted key file');
    throw error;
  }
}

/** Recompute the entire verified candidate again before any output. Accept
 * only independently verifiable signatures over its two literal envelopes;
 * the output directory contains exactly six public assets (no private
 * evidence/key). A failed partial exclusive output is retained, not reused. */
export function writeSignedCandidate(prepared,signatures) {
  const proof=signingCandidates.get(prepared);
  fail(proof,'Expected a revalidated signing candidate');
  const refreshed=prepareSigningCandidate(proof.opts),fresh=signingCandidates.get(refreshed);
  fail(fresh.summary.equals(proof.summary)&&fresh.publicPin===proof.publicPin,
    'Reviewed signing candidate changed');
  fields(signatures,['rebirth-update.sig','rebirth-bootstrap.sig'],'detached release signatures');
  const pub=createPublicKey({key:Buffer.concat([Buffer.from('302a300506032b6570032100','hex'),
    Buffer.from(fresh.publicPin,'hex')]),format:'der',type:'spki'});
  const signed=new Map(fresh.assets);
  for(const stem of ['rebirth-update','rebirth-bootstrap']){
    const sig=signatures[stem+'.sig'];
    fail(Buffer.isBuffer(sig)&&sig.length===64&&verify(null,signed.get(stem+'.json'),pub,sig),
      'Detached release signature does not authenticate the reviewed envelope');
    signed.set(stem+'.sig',Buffer.from(sig));
  }
  const output=fresh.opts.out;
  outputAbsent(output);
  mkdirSync(output,{recursive:false});
  plainPath(output,true);
  for(const [name,bytes] of signed){
    plainPath(output,true);
    writeFileSync(join(output,name),bytes,{flag:'wx'});
  }
  exactNames(output,[...signed.keys()]);
  for(const [name,bytes] of signed)fail(readPlain(join(output,name),bytes.length).equals(bytes),'Signed output verification failed');
  return {
    ...fresh.info,kind:'rebirth-signed-candidate',signatures_present:true,release_ready:false,
    // Signing does not grant approval to publish or claim live QA readiness.
    assets:[...signed].sort(([a],[b])=>sort(a,b)).map(([path,bytes])=>digestRecord(path,bytes)),
  };
}

if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  try{
    fail(process.platform==='win32'&&process.arch==='x64'&&process.versions.node==='26.5.0','Requires pinned Windows x64 Node 26.5.0');
    const args=parseOfflineArgs(process.argv.slice(2));
    const checkout=fileURLToPath(new URL('../../',import.meta.url));
    requireNeutralCheckoutPath(checkout,process.env.SystemRoot||process.env.SYSTEMROOT);
    if(args.mode==='review-plan'){
      const proposal=planReview({...args,checkout});
      process.stdout.write(proposal.raw);
      console.error('Proposed review only; independent approval required. SHA-256: '+proposal.reviewSha256);
    } else {
      const prepared=preflightRelease({...args,checkout});
      if(args.mode==='package')writeUnsignedCandidate(prepared,args.out);
      console.log(JSON.stringify(prepared.summary,null,2));
      console.log('Unsigned candidate only. No signatures, live install verification, or publication.');
    }
  }catch(error){console.error('RELEASE PREFLIGHT FAILED: '+error.message);process.exitCode=1;}
}
