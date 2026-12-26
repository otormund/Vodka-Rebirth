// Offline public core Release recipe. No install, signing, game, update or
// network operation. The explicit release mode is for the reviewed release
// operator; preflight and tests never invoke Cargo or compile shaders.
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {readFileSync as read, writeFileSync, readdirSync, lstatSync, realpathSync, mkdirSync, mkdtempSync, statfsSync} from 'node:fs';
import {join, resolve, relative, dirname, basename, sep, isAbsolute} from 'node:path';
import {fileURLToPath} from 'node:url';
import {homedir} from 'node:os';
import {stateId, validBuildId, releaseBuildId, inspectCrates, verifyChild, requireNeutralCheckoutPath} from './build.mjs';
export {requireNeutralCheckoutPath} from './build.mjs';
import {expectedShaderInventory, verifyReleaseExecutable} from './release-package.mjs';

const ROOT=fileURLToPath(new URL('../../',import.meta.url));
const TARGET='x86_64-pc-windows-msvc';
const REGISTRY='registry+https://github.com/rust-lang/crates.io-index';
const REGISTRY_DIR='index.crates.io-1949cf8c6b5b557f';
const CORE_LOCK_LF='d7295ad28315ba81ad1404923b89ff903626321eff2eb9eb9e6d44273b8616de';
const SHADER_PREFIX='shader-replace/';
const SHADOW='191ecaed66eea3b1.compute.dxil';
const PIN_PATH='launcher/src-tauri/src/updater/update-public-key.hex';
const RETIRED_PATH='crates/larp-gpu/src/retired_shaders.rs';
const MAX_BLOB=16*1024*1024, MAX_SNAPSHOT=256*1024*1024, MAX_COUNT=4096, MAX_SHADER=16*1024*1024;
const SHA256=/^[0-9a-f]{64}$/;
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
const fail=(ok,message)=>{if(!ok)throw Error(message)};
const order=(a,b)=>a<b?-1:a>b?1:0;
const stablePairs=map=>[...map].sort(([a],[b])=>order(a,b));
const digestText=text=>sha(Buffer.from(text,'utf8'));
const equalPath=(a,b)=>process.platform==='win32'?resolve(a).toLowerCase()===resolve(b).toLowerCase():resolve(a)===resolve(b);

// Pins are the previously verified local baseline tool inputs. Match the
// installed release tools, not a subsequently substituted PATH executable.
export const CORE_TOOL_PINS=Object.freeze({
  nodeSha256:'119d6fa70e6ae1b15b90688ab6bcc8e3a2819acea021af196895cab1843645af',
  cargoSha256:'c37545ec61d48d31bdefce53280ecab61c4ea54eaace372fac6a0316c6e165d9',
  rustcSha256:'ca9988af88b1463f6857fdfe909299fee50a63260b3e5f7dbcb5b4d3318b27bc',
  rustcDriverSha256:'50b9168c1d7bf98a7c4417eed0c8098daab7033b13ebb0bca752945708ea9ec7',
  installedLinkSha256:'49a5df25c3182a22684375b1d62a025016deffccea247894fe5ca2c85610c6a6',
  installedClSha256:'e87e78b3ef6580b75aebda843f8a22e874612d9f766344046551399f898eb226',
  installedLibSha256:'69317eda3d44fd723b959c87d5a3b0617e3b7be70b02ff3f51ec45288ec559d2',
  installedC1xxSha256:'a9348b973d399e7e042a79be7e22dc054e008381a2ef3d9f394300e41aa47470',
  installedC2Sha256:'e2fdfd6505cd6e9b670922733a914fbf22cae5d226943290548f24eaf699267a',
  installedMspdbSha256:'51c1a191ba6ec8fc3c364c356e0379dfc41787ff6f9b74972e93f89f5a297589',
  installedRcSha256:'9e2ee68da28b3318f50a9f1008d64567a9b402bda384a007a9b71a3f16bd011b',
  dxcSha256:'073a5d88b2643622905677ef463d1ca3d4dcc7ae4a8295431d36377a57e599d8',
  dxcompilerSha256:'495033935c058fc6d318ac257afdfa910795bf41b7e5ba905a0e7191dc8bd4fa',
  dxilSha256:'db108ffef7bcecb984bdccf2b4725719d65b2ce7f1ebc40019dbe6c5a7016e09',
  gitSha256:'e7a4965b06aa75ac8f1ed6799e19567c30a268e4f12412e748d162c04414d0f0',
});
const PINS=CORE_TOOL_PINS;
export function verifyCoreToolReceipt(tools){
  const fields=[...Object.keys(PINS),'target','node','git','cargo','rustc','msvc','windowsSdkPresent'].sort(order);
  fail(tools&&Object.keys(tools).sort(order).join('|')===fields.join('|'),'Unexpected core tool evidence fields');
  fail(tools.target===TARGET&&tools.node==='v26.5.0'&&tools.git==='git version 2.56.1.windows.2'&&
    /^cargo 1\.98\.1 \(797e8a9bc /.test(tools.cargo)&&tools.rustc.startsWith('rustc 1.98.1')&&
    tools.rustc.includes('commit-hash: 48a229ceaefd4985c50990b14116b6d856af0985')&&tools.rustc.includes('host: '+TARGET)&&
    tools.msvc==='14.44.35207'&&tools.windowsSdkPresent==='10.0.26100.0',
    'Core tool versions differ from the pinned release baseline');
  fail(Object.entries(PINS).every(([key,digest])=>tools[key]===digest),'Core tool digest differs from the pinned release baseline');
  return true;
}

export function parseCoreArgs(argv) {
  const [mode,...rest]=argv;
  fail(mode==='preflight'||mode==='release','Select preflight or release');
  let reviewedCommit,buildId;
  while(rest.length){
    const flag=rest.shift(),value=rest.shift();
    if(flag==='--reviewed-commit'&&!reviewedCommit&&/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(value||'')){reviewedCommit=value;continue}
    if(flag==='--build-id'&&!buildId&&validBuildId(value)){buildId=value;continue}
    throw Error('Unknown, invalid or duplicate core build argument: '+flag);
  }
  fail(reviewedCommit&&buildId,'An exact reviewed commit and paired --build-id are required');
  return {mode,reviewedCommit,buildId};
}

export function validateCheckout(args, facts) {
  const {commit,status,diff,untracked,origin,pin}=facts;
  fail(args.reviewedCommit===commit && /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/.test(commit),'HEAD is not the exact reviewed commit');
  fail(status===''&&diff===''&&Array.isArray(untracked)&&untracked.length===0,'Release requires a clean committed checkout');
  fail(origin==='https://github.com/otormund/Vodka-Rebirth.git'||origin==='https://github.com/otormund/Vodka-Rebirth','Not the Rebirth public checkout origin');
  const source={commit,dirty:false,stateSha256:stateId({commit,status,diff:digestText(diff),untracked})};
  releaseBuildId('release',args.buildId,source,pin);
  return {source,publicPinSha256:sha(Buffer.from(pin.replace(/\r?\n$/,''),'hex'))};
}

export function verifyLockBytes(blob,worktree,expected=CORE_LOCK_LF) {
  fail(Buffer.isBuffer(blob)&&Buffer.isBuffer(worktree)&&blob.equals(worktree),'Core lock worktree bytes differ from the reviewed Git blob');
  const normalized=digestText(blob.toString('utf8').replace(/\r\n/g,'\n'));
  fail(normalized===expected,'Core Cargo.lock pin mismatch; review dependency changes first');
  return {sha256:sha(blob),lfSha256:normalized};
}

function validRelative(p) {
  fail(typeof p==='string'&&p.length>0&&p.length<=512&&/^[\x20-\x7e]+$/.test(p),'Invalid tracked path');
  const parts=p.split('/');
  for(const name of parts) fail(name!==''&&name!=='.'&&name!=='..'&&name.toLowerCase()!=='.git'&&
    !/[<>:"\\|?*~]/.test(name)&&!/[. ]$/.test(name)&&
    !/^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\.|$)/i.test(name),'Unsafe Windows path: '+p);
  return parts;
}

export function parseGitTree(raw,algorithm) {
  fail(algorithm==='sha1'||algorithm==='sha256','Unsupported Git object format');
  const text=Buffer.isBuffer(raw)?raw.toString('utf8'):raw;
  fail(typeof text==='string'&&text.endsWith('\0'),'Incomplete Git tree inventory');
  const rows=text.slice(0,-1).split('\0'), seen=new Map(), files=[];
  fail(rows.length>0&&rows.length<=MAX_COUNT,'Invalid source tree count');
  const length=algorithm==='sha1'?40:64;
  for(const row of rows) {
    const m=/^(100644|100755) blob ([0-9a-f]+)\t(.+)$/.exec(row);
    fail(m&&m[2].length===length,'Only regular tracked Git blobs may enter the build');
    const parts=validRelative(m[3]);
    for(let i=1;i<=parts.length;i++){
      const name=parts.slice(0,i).join('/'), folded=name.toLowerCase(), file=i===parts.length, prior=seen.get(folded);
      if(prior) fail(prior.name===name&&!prior.file&&!file,'Duplicate, case-aliased or overlapping source path: '+name);
      else seen.set(folded,{name,file});
    }
    files.push({path:m[3],oid:m[2],mode:m[1]});
  }
  return files;
}

export function decodeGitBatch(tree,batch,algorithm) {
  fail(Array.isArray(tree)&&Buffer.isBuffer(batch)&&batch.length<=MAX_SNAPSHOT+MAX_COUNT*256,'Git blob response exceeds limits');
  const files=[];let at=0,total=0;
  for(const entry of tree){
    const end=batch.indexOf(10,at);
    fail(end>=at&&end-at<=128,'Invalid Git blob header');
    const m=/^([0-9a-f]+) blob (0|[1-9][0-9]*)$/.exec(batch.toString('ascii',at,end));
    fail(m&&m[1]===entry.oid,'Git object identity changed');
    const len=Number(m[2]);
    fail(Number.isSafeInteger(len)&&len<=MAX_BLOB&&end+1+len<batch.length,'Git blob exceeds bounds');
    const bytes=batch.subarray(end+1,end+1+len);
    fail(batch[end+1+len]===10,'Invalid Git blob terminator');
    const oid=createHash(algorithm).update(Buffer.from('blob '+len+'\0')).update(bytes).digest('hex');
    fail(oid===entry.oid,'Git blob content does not match its object ID');
    total+=len;fail(total<=MAX_SNAPSHOT,'Committed source inventory exceeds snapshot bound');
    files.push({...entry,bytes,sha256:sha(bytes)});at=end+2+len;
  }
  fail(at===batch.length,'Unexpected bytes following Git blob inventory');
  return files;
}

function plain(path,{directory=false,optional=false,limit=MAX_SNAPSHOT}={}){
  let s;
  try{s=lstatSync(path)}catch(e){if(optional&&e.code==='ENOENT')return null;throw e}
  fail(!s.isSymbolicLink()&&(directory?s.isDirectory():s.isFile()),'Unexpected local file type: '+path);
  fail(equalPath(realpathSync(path),path),'Refusing redirected build path: '+path);
  if(!directory)fail(s.size<=limit,'Build input exceeds bound: '+path);
  return s;
}
function readPlain(path,limit=MAX_SNAPSHOT){const s=plain(path,{limit});const bytes=read(path);fail(bytes.length===s.size,'Build input changed during read: '+path);return bytes}
function snapshotFileDigest(files){return stateId(files.map(f=>[f.path,f.sha256]).sort(([a],[b])=>order(a,b)))}
function writeNew(root,path,bytes){
  validRelative(path);
  const to=verifyChild(root,join(root,...path.split('/')));
  mkdirSync(dirname(to),{recursive:true});
  plain(root,{directory:true});plain(dirname(to),{directory:true});
  writeFileSync(to,bytes,{flag:'wx'});
}

export function lockedRegistryEntries(text) {
  fail(typeof text==='string','Invalid Cargo.lock');
  const entries=[], seen=new Set();
  const get=(b,key)=>new RegExp('^'+key+' = "([^"]+)"\\r?$','m').exec(b)?.[1];
  for(const pkg of text.split('[[package]]').slice(1)){
    const source=get(pkg,'source');if(!source)continue;
    fail(source===REGISTRY,'Unapproved Cargo dependency source: '+source);
    const name=get(pkg,'name'),version=get(pkg,'version'),checksum=get(pkg,'checksum');
    fail(/^[A-Za-z0-9_-]+$/.test(name||'')&&/^[0-9A-Za-z.+-]+$/.test(version||'')&&SHA256.test(checksum||''),'Invalid locked registry package');
    const key=name+'@'+version;
    fail(!seen.has(key),'Duplicate locked registry package: '+key);seen.add(key);
    entries.push({name,version,checksum,key,file:name+'-'+version+'.crate'});
  }
  fail(entries.length>0&&entries.length<=MAX_COUNT,'No bounded locked registry inventory');
  return entries.sort((a,b)=>order(a.key,b.key));
}

function sparsePath(name){
  const n=name.toLowerCase();
  return n.length===1?'1/'+n:n.length===2?'2/'+n:n.length===3?'3/'+n[0]+'/'+n:n.slice(0,2)+'/'+n.slice(2,4)+'/'+n;
}

export function readRegistryInputs(cargoHome,entries){
  const cache=join(cargoHome,'registry','cache',REGISTRY_DIR),index=join(cargoHome,'registry','index',REGISTRY_DIR);
  plain(cache,{directory:true});plain(index,{directory:true});
  const config=readPlain(join(index,'config.json'),4096),urls=JSON.parse(config.toString('utf8'));
  fail(Object.keys(urls).sort().join('|')==='api|dl'&&urls.dl==='https://static.crates.io/crates'&&urls.api==='https://crates.io','Unexpected registry configuration');
  const files=new Map([['registry/index/'+REGISTRY_DIR+'/config.json',config]]);
  const archives=[],missing=[];let bytesTotal=0,indexTotal=config.length;
  for(const entry of entries){
    const archive=join(cache,entry.file),indexPath='.cache/'+sparsePath(entry.name);
    const idxKey='registry/index/'+REGISTRY_DIR+'/'+indexPath;
    const archiveMeta=plain(archive,{optional:true,limit:MAX_SNAPSHOT});
    if(!files.has(idxKey)){
      const ip=join(index,...indexPath.split('/')),meta=plain(ip,{optional:true,limit:32*1024*1024});
      if(meta){const cached=readPlain(ip,32*1024*1024);indexTotal+=cached.length;fail(indexTotal<=128*1024*1024,"Sparse index exceeds budget");files.set(idxKey,cached);}
      else fail(!archiveMeta,'Missing sparse index for cached package: '+entry.key);
    }
    if(!archiveMeta){missing.push(entry.key);continue}
    const bytes=readPlain(archive,MAX_SNAPSHOT);
    fail(sha(bytes)===entry.checksum,'Locked archive checksum mismatch: '+entry.key);
    bytesTotal+=bytes.length;fail(bytesTotal<=MAX_SNAPSHOT,'Locked crate archives exceed budget');
    files.set('registry/cache/'+REGISTRY_DIR+'/'+entry.file,bytes);
    archives.push([entry.file,entry.checksum]);
  }
  fail(archives.length>0,'No verified offline crate archives');
  return {files,verified:archives.length,missing,archivesSha256:stateId(archives.sort(([a],[b])=>order(a,b)))};
}

export function stageRegistryInputs(output,inputs){
  plain(dirname(output),{directory:true});mkdirSync(output);
  for(const [p,bytes] of stablePairs(inputs.files)){
    fail(p.startsWith('registry/cache/'+REGISTRY_DIR+'/')||p.startsWith('registry/index/'+REGISTRY_DIR+'/'),'Refusing nonregistry input');
    writeNew(output,p,bytes);
  }
}

export function shaderPackFingerprint(files){
  const h=createHash('sha256');
  for(const [p,bytes] of stablePairs(files)){
    fail(p.startsWith(SHADER_PREFIX)&&Buffer.isBuffer(bytes),'Invalid shader fingerprint input');
    h.update(p.slice(SHADER_PREFIX.length)).update(Buffer.from([0])).update(createHash('sha256').update(bytes).digest());
  }
  return h.digest('hex');
}

export function verifyCompiledShaders(tracked,retiredSource,compiled){
  const sources=[...tracked.keys()];
  const all=expectedShaderInventory(sources,'const RETIRED: &[&str] = &[];');
  const ship=expectedShaderInventory(sources,retiredSource);
  fail(compiled.size===all.length&&all.every(p=>compiled.has(p)),'Fresh compiled shader inventory missing or unlisted member');
  for(const p of all){
    const bytes=compiled.get(p);
    fail(Buffer.isBuffer(bytes)&&bytes.length>0&&bytes.length<=MAX_SHADER,'Invalid compiled shader size: '+p);
    if(p.endsWith('.dxil'))fail(bytes.length>=32&&bytes.subarray(0,4).equals(Buffer.from('DXBC')),'Invalid DXIL container: '+p);
    else fail(bytes.equals(tracked.get('shaders/replace/'+p.slice(SHADER_PREFIX.length))),'Compiled sidecar differs from tracked shader source: '+p);
  }
  fail(!compiled.get(SHADER_PREFIX+SHADOW).equals(compiled.get(SHADER_PREFIX+'nvidia-od/'+SHADOW)),'NVIDIA OD shadow shader is not a separate compiled variant');
  const selected=new Map(ship.map(p=>[p,compiled.get(p)]));
  const observed=shaderPackFingerprint(selected);
  // Build evidence binds these fresh compiled bytes. The packager must
  // independently verify this aggregate and all per-member digests before
  // the author authenticates the exact release manifest.
  return {count:ship.length,sha256:observed,files:ship.map(path=>({path,bytes:selected.get(path).length,sha256:sha(selected.get(path))}))};
}

export function coreBuildArgs(){
  return ['build','--locked','--offline','--release','-j','3','-p','larp','--bin','vodka','--target',TARGET];
}

export function strictCoreEnvironment(p,id,commit,epoch){
  return {
    SYSTEMROOT:p.system,WINDIR:p.system,SYSTEMDRIVE:p.system.slice(0,2),
    PATHEXT:'.COM;.EXE;.BAT;.CMD',PATH:[p.rust,p.msvcBin,p.sdkBin,join(p.system,'System32'),p.system].join(';'),
    TEMP:p.temp,TMP:p.temp,USERPROFILE:p.temp,LOCALAPPDATA:p.temp,APPDATA:p.temp,HOME:p.temp,
    INCLUDE:p.include.join(';'),LIB:p.libDirs.join(';'),LIBPATH:p.libDirs.join(';'),
    VCToolsInstallDir:p.msvcRoot+sep,WindowsSdkDir:p.sdkRoot+sep,WindowsSDKVersion:'10.0.26100.0'+sep,
    VSCMD_ARG_HOST_ARCH:'x64',VSCMD_ARG_TGT_ARCH:'x64',
    RUSTC:join(p.rust,'rustc.exe'),RUSTUP_AUTO_INSTALL:'0',CARGO_NET_OFFLINE:'true',CARGO_INCREMENTAL:'0',CARGO_HOME:p.cargoHome,CARGO_TARGET_DIR:p.target,
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER:p.link,
    CC_x86_64_pc_windows_msvc:p.cl,CXX_x86_64_pc_windows_msvc:p.cl,AR_x86_64_pc_windows_msvc:p.lib,
    DXC:p.dxc,VODKA_BUILD_ID:id,VODKA_SOURCE_COMMIT:commit,SOURCE_DATE_EPOCH:epoch,
  };
}

export function makeCoreReceipt({buildId,source,publicPinSha256,tools,locks,snapshot,crates,binary,shaders}){
  fail(validBuildId(buildId)&&source.commit.startsWith(buildId.slice(0,12))&&!source.dirty&&SHA256.test(source.stateSha256)&&SHA256.test(publicPinSha256),'Invalid reviewed core evidence');
  const prefix=/^target\/rebirth-clean-release-[A-Za-z0-9_-]+$/.exec(dirname(snapshot.path).split(sep).join('/'))?.[0];
  fail(prefix&&snapshot.path===prefix+'/snapshot'&&binary.path===prefix+'/'+TARGET+'/release/vodka.exe'&&shaders.path===prefix+'/shader-replace','Invalid isolated core receipt paths');
  fail(Number.isSafeInteger(snapshot.count)&&snapshot.count>0&&SHA256.test(snapshot.sha256)&&Number.isSafeInteger(binary.bytes)&&binary.bytes>0&&SHA256.test(binary.sha256),'Incomplete core artifact receipt');
  fail(shaders.files.length===shaders.count&&shaders.count>0&&SHA256.test(shaders.sha256)&&SHA256.test(crates.archivesSha256),'Incomplete verified inventory receipt');
  const paths=shaders.files.map(f=>{fail(f.path.startsWith(SHADER_PREFIX)&&Number.isSafeInteger(f.bytes)&&f.bytes>0&&f.bytes<=MAX_SHADER&&SHA256.test(f.sha256),'Invalid shader evidence');return f.path});
  fail(new Set(paths).size===paths.length&&paths.every((x,i)=>i===0||paths[i-1]<x),'Shader evidence is not an exact sorted inventory');
  fail(Number.isSafeInteger(crates.locked)&&Number.isSafeInteger(crates.verified)&&Number.isSafeInteger(crates.nativePackages)&&crates.locked>=crates.verified&&crates.verified>=crates.nativePackages&&crates.nativePackages>0&&Array.isArray(crates.absentOutsideNativeGraph)&&crates.absentOutsideNativeGraph.length===crates.locked-crates.verified,'Incomplete locked dependency evidence');
  fail(locks?.['Cargo.lock']?.lfSha256===CORE_LOCK_LF&&SHA256.test(locks['Cargo.lock'].sha256),'Missing reviewed core lock evidence');
  verifyCoreToolReceipt(tools);
  return {schema:1,product:'Vodka Rebirth Core',mode:'release',buildId,cleanNativeTarget:true,source,publicPinSha256,tools,locks,snapshot,crates,binary,shaders};
}

function runTool(exe,args,{cwd=ROOT,env=process.env,input,display=false,binary=false}={}){
  const child=spawnSync(exe,args,{cwd,env,input,stdio:display?'inherit':'pipe',encoding:binary?null:'utf8',maxBuffer:MAX_SNAPSHOT+MAX_COUNT*256,windowsHide:true,shell:false});
  if(child.error)throw child.error;
  fail(child.status===0,basename(exe)+' '+args[0]+' failed ('+child.status+'): '+String(child.stderr||'').slice(-1600));
  return binary?child.stdout:String(child.stdout||'').trimEnd();
}
function gitPath(){
  fail(process.platform==='win32'&&isAbsolute(process.env.ProgramFiles||''),'Pinned local Git for Windows required');
  const exe=join(process.env.ProgramFiles,'Git','ucrt64','bin','git.exe');
  fail(sha(readPlain(exe,16*1024*1024))===PINS.gitSha256,'Pinned Git executable mismatch');
  return exe;
}
function git(args,options={}){
  // Read-only pinned Git; no fetch, checkout, hooks, inherited Git config
  // overrides, filters, or credentials.
  const exe=gitPath(),system=process.env.SystemRoot||process.env.SYSTEMROOT;
  fail(isAbsolute(system||''),'Missing Windows system root');
  const env={SYSTEMROOT:system,WINDIR:system,PATH:[dirname(exe),join(system,'System32')].join(';'),
    GIT_OPTIONAL_LOCKS:'0',GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:'NUL',GIT_TERMINAL_PROMPT:'0'};
  return runTool(exe,['--no-replace-objects',...args],{env,...options});
}
function checkoutFacts(){
  fail(equalPath(git(['rev-parse','--show-toplevel']),ROOT),'Core release recipe must run from the reviewed checkout');
  const commit=git(['rev-parse','HEAD']),status=git(['status','--porcelain=v1','--untracked-files=all','-z']),
    diff=git(['diff','--no-ext-diff','--no-textconv','--binary','HEAD']),
    untracked=git(['ls-files','--others','--exclude-standard','-z']).split('\0').filter(Boolean);
  return {commit,status,diff,untracked,origin:git(['remote','get-url','origin']),pin:readPlain(join(ROOT,PIN_PATH),128).toString('utf8')};
}
function immutableSnapshot(commit){
  const algorithm=git(['rev-parse','--show-object-format']);
  const tree=parseGitTree(git(['ls-tree','-rz','--full-tree',commit],{binary:true}),algorithm);
  // Batch-check advertised sizes before asking Git for any raw object buffer.
  const input=tree.map(x=>x.oid).join('\n')+'\n';
  const sizes=git(['cat-file','--batch-check'],{input}).split(/\r?\n/);
  fail(sizes.length===tree.length,'Incomplete Git blob size inventory');
  let total=0;
  for(let i=0;i<sizes.length;i++){
    const m=/^([0-9a-f]+) blob (0|[1-9][0-9]*)$/.exec(sizes[i]);
    fail(m&&m[1]===tree[i].oid&&Number(m[2])<=MAX_BLOB,'Unexpected committed blob size');
    total+=Number(m[2]);fail(total<=MAX_SNAPSHOT,'Source snapshot exceeds release budget');
  }
  return decodeGitBatch(tree,git(['cat-file','--batch'],{input,binary:true}),algorithm);
}
function exactBuildTools(){
  fail(process.platform==='win32'&&process.arch==='x64'&&process.versions.node==='26.5.0','Requires pinned x64 Windows Node 26.5.0');
  const user=homedir(),rust=join(process.env.RUSTUP_HOME||join(user,'.rustup'),'toolchains','1.98.1-'+TARGET,'bin');
  const cargo=join(rust,'cargo.exe'),rustc=join(rust,'rustc.exe');
  const system=process.env.SystemRoot||process.env.SYSTEMROOT;
  const pf=process.env['ProgramFiles(x86)'];
  fail(system&&pf&&isAbsolute(system)&&isAbsolute(pf),'Missing local Windows SDK paths');
  plain(system,{directory:true});plain(join(system,'System32'),{directory:true});
  const vswhere=join(pf,'Microsoft Visual Studio','Installer','vswhere.exe');
  fail(sha(readPlain(vswhere,16*1024*1024))==='c54f3b7c9164ea9a0db8641e81ecdda80c2664ef5a47c4191406f848cc07c662','Visual Studio locator hash mismatch');
  const locatorEnv={SYSTEMROOT:system,WINDIR:system,PATH:join(system,'System32'),ProgramFiles:process.env.ProgramFiles||'', 'ProgramFiles(x86)':pf};
  const vs=runTool(vswhere,['-latest','-products','*','-requires','Microsoft.VisualStudio.Component.VC.Tools.x86.x64','-property','installationPath'],{env:locatorEnv});
  fail(isAbsolute(vs),'Missing installed MSVC');
  const msvc=readPlain(join(vs,'VC','Auxiliary','Build','Microsoft.VCToolsVersion.default.txt'),128).toString('utf8').trim();
  fail(msvc==='14.44.35207','MSVC baseline changed');
  const msvcRoot=join(vs,'VC','Tools','MSVC',msvc),msvcBin=join(msvcRoot,'bin','Hostx64','x64');
  const sdkRoot=join(pf,'Windows Kits','10'),sdk='10.0.26100.0',sdkBin=join(sdkRoot,'bin',sdk,'x64');
  const paths={
    nodeSha256:process.execPath,cargoSha256:cargo,rustcSha256:rustc,gitSha256:gitPath(),
    rustcDriverSha256:join(rust,'rustc_driver-573e106f78c6e3e0.dll'),
    installedLinkSha256:join(msvcBin,'link.exe'),installedClSha256:join(msvcBin,'cl.exe'),installedLibSha256:join(msvcBin,'lib.exe'),
    installedC1xxSha256:join(msvcBin,'c1xx.dll'),installedC2Sha256:join(msvcBin,'c2.dll'),installedMspdbSha256:join(msvcBin,'mspdb140.dll'),
    installedRcSha256:join(sdkBin,'rc.exe'),dxcSha256:join(sdkBin,'dxc.exe'),dxcompilerSha256:join(sdkBin,'dxcompiler.dll'),dxilSha256:join(sdkBin,'dxil.dll'),
  };
  const hashes=Object.fromEntries(Object.entries(paths).map(([key,path])=>{const digest=sha(readPlain(path));fail(digest===PINS[key],'Pinned tool mismatch: '+key);return [key,digest]}));
  const versionsEnv={SYSTEMROOT:system,WINDIR:system,PATH:[rust,join(system,'System32')].join(';'),RUSTUP_AUTO_INSTALL:'0',CARGO_NET_OFFLINE:'true'};
  const rustv=runTool(rustc,['-vV'],{env:versionsEnv}),cargov=runTool(cargo,['-V'],{env:versionsEnv});
  fail(rustv.includes('commit-hash: 48a229ceaefd4985c50990b14116b6d856af0985')&&rustv.includes('host: '+TARGET)&&/^cargo 1\.98\.1 \(797e8a9bc /.test(cargov),'Pinned Rust version changed');
  const include=[join(msvcRoot,'include'),...['ucrt','shared','um','winrt'].map(n=>join(sdkRoot,'Include',sdk,n))];
  const libDirs=[join(msvcRoot,'lib','x64'),...['ucrt','um'].map(n=>join(sdkRoot,'Lib',sdk,n,'x64'))];
  for(const dir of [...include,...libDirs])plain(dir,{directory:true});
  return {cargo,paths,system,rust,msvcRoot,msvcBin,sdkRoot,sdkBin,include,libDirs,dxc:paths.dxcSha256,cl:paths.installedClSha256,link:paths.installedLinkSha256,lib:paths.installedLibSha256,
    record:{target:TARGET,node:process.version,git:git(["--version"]),cargo:cargov,rustc:rustv,msvc,windowsSdkPresent:sdk,...hashes}};
}

function noOtherCargoConfig(snapshot){
  // Cargo also searches ancestor directories. The only allowed checkout
  // ancestor config is the same committed .cargo/config.toml it stages below.
  for(let dir=dirname(snapshot);;dir=dirname(dir)){
    for(const name of ['config','config.toml']){
      const candidate=join(dir,'.cargo',name);
      const s=plain(candidate,{optional:true,limit:1024*1024});
      if(s)fail(equalPath(dir,ROOT)&&name==='config.toml'&&readPlain(candidate).equals(readPlain(join(snapshot,'.cargo','config.toml'))),'Unexpected ancestor Cargo configuration: '+candidate);
    }
    if(dirname(dir)===dir)break;
  }
}

function compiledInventory(directory){
  plain(directory,{directory:true});const files=new Map();
  function walk(dir,sub){
    for(const name of readdirSync(dir).sort(order)){
      const p=join(dir,name),member=SHADER_PREFIX+sub+name;
      const st=lstatSync(p);
      fail(!st.isSymbolicLink()&&equalPath(realpathSync(p),p),'Linked compiled shader output');
      if(st.isDirectory()){
        fail(!sub&&name==='nvidia-od','Unexpected output directory: '+member);walk(p,'nvidia-od/');
      }else{fail(st.isFile(),'Unexpected output member: '+member);files.set(member,readPlain(p,MAX_SHADER))}
    }
  }
  walk(directory,'');return files;
}
function repoPath(path){return relative(ROOT,path).split(sep).join('/')}

function preflight(args){
  const facts=checkoutFacts(),validated=validateCheckout(args,facts);
  requireNeutralCheckoutPath(ROOT,process.env.SystemRoot||process.env.SYSTEMROOT);
  plain(ROOT,{directory:true});
  const tree=immutableSnapshot(facts.commit),byPath=new Map(tree.map(x=>[x.path,x.bytes]));
  for(const path of ['Cargo.lock',PIN_PATH,RETIRED_PATH,'.cargo/config.toml'])fail(byPath.has(path),'Missing reviewed source input: '+path);
  fail(byPath.get(PIN_PATH).equals(readPlain(join(ROOT,PIN_PATH),128)),'Public key pin changed from reviewed blob');
  const locks={'Cargo.lock':verifyLockBytes(byPath.get('Cargo.lock'),readPlain(join(ROOT,'Cargo.lock'),16*1024*1024))};
  const tools=exactBuildTools();verifyCoreToolReceipt(tools.record);
  const locked=lockedRegistryEntries(byPath.get('Cargo.lock').toString('utf8'));
  const registry=readRegistryInputs(process.env.CARGO_HOME||join(homedir(),'.cargo'),locked);
  const tracked=new Map(tree.filter(f=>f.path.startsWith('shaders/replace/')).map(f=>[f.path,f.bytes]));
  const retired=byPath.get(RETIRED_PATH).toString('utf8');
  const expected=expectedShaderInventory([...tracked.keys()],retired);
  return {validated,facts,tree,byPath,locks,tools,locked,registry,tracked,retired,expected,
    snapshotSha256:snapshotFileDigest(tree)};
}

function release(args,input){
  const {validated,facts,tree,locks,tools,registry,tracked,retired,snapshotSha256}=input;
  const parent=join(ROOT,'target');
  const existing=plain(parent,{optional:true,directory:true});
  const space=statfsSync(existing?parent:ROOT,{bigint:true});
  fail(space.bavail*space.bsize>=32n*1024n**3n,'Fresh core Release workspace requires at least 32 GiB free; nothing removed');
  if(!existing)mkdirSync(parent);
  plain(parent,{directory:true});
  const out=mkdtempSync(join(parent,'rebirth-clean-release-'));
  verifyChild(parent,out);plain(out,{directory:true});
  const snapshot=join(out,'snapshot');mkdirSync(snapshot);
  for(const file of tree)writeNew(snapshot,file.path,file.bytes);
  noOtherCargoConfig(snapshot);
  const cargoHome=join(out,'cargo-home');stageRegistryInputs(cargoHome,registry);
  const temp=join(out,'tmp');mkdirSync(temp);
  const epoch=git(['show','-s','--format=%ct',facts.commit]);
  fail(/^[0-9]+$/.test(epoch),'Invalid commit timestamp');
  const env=strictCoreEnvironment({...tools,temp,cargoHome,target:out},args.buildId,facts.commit,epoch);
  // Confirm required offline dependency archives before the compiler runs.
  const metadata=JSON.parse(runTool(tools.cargo,['metadata','--locked','--offline','--format-version','1','--filter-platform',TARGET],{cwd:snapshot,env}));
  for(const pkg of metadata.packages){
    const allowed=pkg.source?join(cargoHome,'registry','src'):snapshot;
    verifyChild(allowed,pkg.manifest_path);
    plain(pkg.manifest_path);
  }
  const crateEvidence=inspectCrates(readPlain(join(snapshot,'Cargo.lock')).toString('utf8'),metadata.packages,join(cargoHome,'registry','cache'));
  fail(crateEvidence.verified===registry.verified&&crateEvidence.nativePackages>0,'Verified dependency inventory differs');
  runTool(tools.cargo,coreBuildArgs(),{cwd:snapshot,env,display:true});
  const bin=join(out,TARGET,'release','vodka.exe'),exe=readPlain(bin,128*1024*1024);
  verifyReleaseExecutable(exe,args.buildId);
  const compiled=compiledInventory(join(snapshot,'target','shader-replace'));
  const shaderEvidence=verifyCompiledShaders(tracked,retired,compiled);
  for(const file of shaderEvidence.files)writeNew(out,file.path,compiled.get(file.path));
  // Recheck the same source blobs, lock and tool inputs before attesting.
  const after=validateCheckout(args,checkoutFacts());
  fail(after.source.stateSha256===validated.source.stateSha256&&after.publicPinSha256===validated.publicPinSha256,'Reviewed source changed during build');
  for(const f of tree)fail(sha(readPlain(join(snapshot,...f.path.split('/')),MAX_BLOB))===f.sha256,'Tracked build snapshot changed: '+f.path);
  for(const [name,path] of Object.entries(tools.paths))fail(sha(readPlain(path))===PINS[name],'Tool input changed during build: '+name);
  verifyLockBytes(readPlain(join(snapshot,'Cargo.lock')),readPlain(join(ROOT,'Cargo.lock')));
  fail(sha(readPlain(bin,128*1024*1024))===sha(exe),'Core output changed before receipt');
  for(const f of shaderEvidence.files)fail(sha(readPlain(join(out,...f.path.split('/')),MAX_SHADER))===f.sha256,'Staged shader changed before receipt: '+f.path);
  const receipt=makeCoreReceipt({buildId:args.buildId,...validated,tools:tools.record,locks,
    snapshot:{path:repoPath(snapshot),count:tree.length,sha256:snapshotSha256},
    crates:{...crateEvidence,archivesSha256:registry.archivesSha256},
    binary:{path:repoPath(bin),bytes:exe.length,sha256:sha(exe)},
    shaders:{path:repoPath(join(out,'shader-replace')),...shaderEvidence}});
  writeFileSync(join(out,'core-build.json'),JSON.stringify(receipt,null,2)+'\n',{flag:'wx'});
  console.log('Core release receipt: '+repoPath(join(out,'core-build.json')));
}

if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  try{
    const args=parseCoreArgs(process.argv.slice(2)),input=preflight(args);
    if(args.mode==='preflight')console.log('Read-only preflight passed; no compile or receipt. Reviewed '+input.facts.commit+'; '+input.registry.verified+' verified cached archives; '+input.expected.length+' expected shipped shaders.');
    else release(args,input);
  }catch(e){console.error('CORE BUILD REFUSED: '+e.message);process.exitCode=1}
}
