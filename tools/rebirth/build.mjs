// Local Windows launcher recipe. Uses only Node stdlib and already installed tools.
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { readFileSync as read, writeFileSync, existsSync, readdirSync, lstatSync, statSync, realpathSync, mkdirSync, mkdtempSync, rmdirSync, unlinkSync, statfsSync } from 'node:fs';
import { dirname, join, resolve, relative, sep, isAbsolute, basename, win32 } from 'node:path';
import { fileURLToPath } from 'node:url';
import { homedir } from 'node:os';

const root = fileURLToPath(new URL('../../', import.meta.url));
const launcher = join(root, 'launcher'), native = join(launcher, 'src-tauri'), target = join(native, 'target');
const triple = 'x86_64-pc-windows-msvc', registry = 'registry+https://github.com/rust-lang/crates.io-index';
const sha = v => createHash('sha256').update(v).digest('hex');
const pins = {
  'launcher/pnpm-lock.yaml': '444c52825af68011cfe584f4c5e2cbc206bcc7fb9ae8e98a3574c6395479cf28',
  'launcher/src-tauri/Cargo.lock': '85898c1a5a407e151ee58161777b3b4bfd69f1355f815c9fce21d6b0c632435c',
  'launcher/pnpm-workspace.yaml': '350185a64bb8ab056eb53bc6fc6aa65280f573b5ce35e4b5ae8544eb3ec2afd7',
};
const insist = (ok, message) => { if (!ok) throw Error(message); };
function call(exe,args,{cwd=root,env=process.env,display=false}={}) {
  const p=spawnSync(exe,args,{cwd,env,stdio:display?'inherit':'pipe',windowsHide:true,maxBuffer:60*1024*1024,encoding:'utf8',shell:false});
  if (p.error) throw p.error;
  insist(p.status===0, basename(exe)+' '+args[0]+' failed ('+p.status+'): '+(p.stderr||'').slice(-1200));
  return (p.stdout||'').trimEnd();
}
// The engine intentionally embeds its compiled-workspace path in runtime
// isolation checks. Require a predictable non-personal author release root
// on the Windows system drive rather than claiming a path-free executable.
export function requireNeutralCheckoutPath(checkoutRoot,systemRoot){
  insist(typeof checkoutRoot==='string'&&typeof systemRoot==='string','Missing neutral release checkout path');
  const drive=win32.parse(systemRoot).root;
  insist(/^[A-Za-z]:\\$/.test(drive),'Expected a local Windows system drive');
  const expected=win32.join(drive,'RebirthRelease','Vodka-Rebirth');
  const given=checkoutRoot.replaceAll('/','\\').replace(/\\+$/,'');
  insist(given.toLowerCase()===expected.toLowerCase()&&win32.resolve(given).toLowerCase()===expected.toLowerCase(),
    'Public release requires the neutral checkout '+expected+'; no files were moved');
  return expected;
}

export function validBuildId(id) {
  if(typeof id!=='string' || !/^[0-9a-f]{12}-[0-9]{14}$/.test(id))return false;
  const t=id.slice(13);
  const iso=t.slice(0,4)+'-'+t.slice(4,6)+'-'+t.slice(6,8)+'T'+t.slice(8,10)+':'+t.slice(10,12)+':'+t.slice(12,14)+'Z';
  const d=new Date(iso);
  return Number.isFinite(d.getTime()) && d.toISOString().replace(/\D/g,'').slice(0,14)===t;
}
export function parseArgs(argv) {
  const [mode,...rest]=argv;let clean=false, pnpm, buildId;
  insist(['check','debug','release'].includes(mode),'Select check, debug or release');
  while(rest.length){
    const arg=rest.shift();
    if(arg==='--clean' && mode!=='check' && !clean){clean=true;continue}
    if(arg==='--pnpm' && !pnpm && rest[0] && !rest[0].startsWith('--')){pnpm=rest.shift();continue}
    if(arg==='--build-id' && mode==='release' && !buildId && validBuildId(rest[0])){buildId=rest.shift();continue}
    throw Error('Unknown or duplicate build argument: '+arg);
  }
  if(mode==='release')insist(buildId,'Release requires an explicit paired --build-id');
  return {mode, clean, pnpm:pnpm||process.env.REBIRTH_PNPM_JS, buildId};
}
export function releaseBuildId(mode,buildId,source,pin) {
  if(mode!=='release'){insist(!buildId,'Only a release can carry a public build ID');return 'dev'}
  insist(!source.dirty,'Release requires a clean committed checkout');
  insist(validBuildId(buildId) && /^[0-9a-f]{40,64}$/.test(source.commit) && buildId.slice(0,12)===source.commit.slice(0,12),'Release build ID must match the source commit');
  const key=pin.replace(/\r?\n$/,'');
  insist(/^[0-9a-f]{64}$/.test(key) && !/^0{64}$/.test(key),'Release requires the configured signing public key');
  return buildId;
}
export function verifyReleaseStamp(bytes,buildId) {
  const ids=[...bytes.toString('latin1').matchAll(/VODKA-BUILD-ID:([a-fA-F0-9]{12}-[0-9]{14});/g)].map(m=>m[1]);
  insist(ids.length>0 && ids.every(id=>id===buildId),'Missing or conflicting paired build stamp');
}

export function readPins(files) {
  const entries=Object.entries(pins).map(([p,expected])=>{
    insist(files[p],'Missing pinned input '+p);
    const raw=files[p], actual=sha(raw);
    insist(sha(raw.toString('utf8').replace(/\r\n/g,'\n'))===expected, 'Dependency pin mismatch: '+p);
    return [p,{sha256:actual,lfSha256:expected}];
  });
  return Object.fromEntries(entries);
}
export function verifyChild(parent, child) {
  const rel=relative(resolve(parent),resolve(child));
  insist(rel && rel!=='..' && !rel.startsWith('..'+sep) && !isAbsolute(rel), 'Path outside build workspace: '+child);
  return resolve(child);
}
function noRedirect(path) {
  insist(resolve(realpathSync(path)).toLowerCase()===resolve(path).toLowerCase(), 'Refusing redirected build path: '+path);
}
// Only delete our fresh stage. Never recurse through junctions; unlink links themselves.
export function cleanupStage(parent,stage) {
  verifyChild(parent,stage);noRedirect(parent);noRedirect(stage);
  insist(dirname(resolve(stage))===resolve(parent) && basename(stage).startsWith('rebirth-stage-'),'Not an owned frontend stage');
  function remove(path) {
    verifyChild(parent,path);
    const s=lstatSync(path);
    if(s.isSymbolicLink()){unlinkSync(path);return}
    noRedirect(path);
    if(s.isDirectory()){for(const child of readdirSync(path))remove(join(path,child));rmdirSync(path)}
    else {insist(s.isFile(),'Unrecognized build entry: '+path);unlinkSync(path)}
  }
  remove(stage);
}
export function scanNpmLock(text) {
  const list=/^packages:\r?\n([\s\S]*?)^snapshots:/m.exec(text)?.[1];
  insist(list, 'Missing pnpm packages list');
  const entries=list.split(/^  (?=\S)/m).slice(1);
  insist(entries.length,'No locked npm registry packages');
  for (const item of entries) {
    const sri=/^\s+resolution: \{integrity: (sha512-[A-Za-z0-9+/]{86}==)\}\r?$/m.exec(item)?.[1];
    insist(sri && Buffer.from(sri.slice(7),'base64').length===64, 'Missing registry SHA-512 integrity: '+item.split('\n')[0]);
  }
  return entries.length;
}
export function inspectCrates(text, required, cache) {
  const get=(b,key)=>new RegExp('^'+key+' = "([^"]+)"\\r?$','m').exec(b)?.[1];
  const dirs=readdirSync(cache,{withFileTypes:true}).filter(d=>d.isDirectory() && /^index\.crates\.io-[a-f0-9]+$/i.test(d.name));
  const entries=new Map(), missing=[];
  let verified=0;
  for(const b of text.split('[[package]]').slice(1)){
    const source=get(b,'source'); if (!source) continue;
    insist(source===registry,'Unapproved Cargo source: '+source);
    const name=get(b,'name'), ver=get(b,'version'), sum=get(b,'checksum');
    insist(/^[a-zA-Z0-9_-]+$/.test(name||'') && /^[\w.+-]+$/.test(ver||'') && /^[0-9a-f]{64}$/.test(sum||''),'Malformed lock entry');
    const key=name+'@'+ver, file=name+'-'+ver+'.crate';
    insist(!entries.has(key),'Duplicate lock entry '+key);entries.set(key,false);
    const found=dirs.map(d=>join(cache,d.name,file)).filter(existsSync);
    if(!found.length){missing.push(key);continue}
    for(const path of found)insist(sha(read(path))===sum,'Checksum mismatch '+key);
    entries.set(key,true);verified++;
  }
  let nativePackages=0;
  for(const p of required) if(p.source){
    const key=p.name+'@'+p.version;
    insist(p.source===registry && entries.has(key),'Native graph package not in approved lock: '+key);
    insist(entries.get(key),'Missing cached native archive: '+key);nativePackages++;
  }
  return {locked:entries.size,verified,nativePackages,absentOutsideNativeGraph:missing};
}
export function profileArgs(mode){
  insist(mode==='release'||mode==='debug','Invalid native profile');
  return ['build','--locked','--offline','--bin','vodka-rebirth-launcher',...(mode==='release'?['--release']:[])];
}
export function checkPE(b) {
  insist(b.length>=64&&b.toString('ascii',0,2)==='MZ','Not a PE executable');
  const o=b.readUInt32LE(60);
  insist(o>=64 && o+6<=b.length && b.readUInt32LE(o)===0x4550 && b.readUInt16LE(o+4)===0x8664,'Not a Windows x64 PE');
}
export const stateId=v=>sha(JSON.stringify(v));
export function sourceState() {
  const git=(...args)=>call('git',args);
  const status=git('status','--porcelain=v1','--untracked-files=all','-z');
  // Only code and documentation suitable for the checkout may be untracked during a dev build.
  const untracked=git('ls-files','--others','--exclude-standard','-z').split('\0').filter(Boolean).map(p=>{
    insist(/^(?:tools\/rebirth\/|scripts\/rebirth\/|docs\/rebirth\/|launcher\/)/.test(p)
      || ['apps/larp/src/public_launch.rs','apps/larp/src/qa_main.rs','apps/larp/src/local_qa.rs','crates/larp-core/src/rebirth_local_qa_policy.rs','crates/larp-game/src/title_identity.rs','crates/larp-core/src/rebirth_native_mod_policy.rs','crates/larp-core/src/rebirth_native_mod_policy_tests.rs','crates/larp-core/src/rebirth_update_start_policy.rs','crates/larp-core/src/rebirth_experimental_int8.rs','crates/larp-core/src/rebirth_experimental_policy.rs','crates/larp-core/src/rebirth_community_policy.rs','crates/larp-core/src/rebirth_experimental_policy_tests.rs','crates/larp-gpu/src/rebirth_experimental.rs','crates/larp-hle/src/modules/gameinput/xinput.rs','crates/larp-hle/src/modules/gameinput/xinput_selection.rs'].includes(p),'Untracked path outside reviewed build scope: '+p);
    const abs=verifyChild(root,join(root,p));noRedirect(abs);
    insist(lstatSync(abs).isFile() && statSync(abs).size<=16*1024*1024,'Unexpected untracked build input: '+p);
    return [p,sha(read(abs))];
  });
  const commit=git('rev-parse','HEAD');
  const diff=sha(git('diff','--no-ext-diff','--no-textconv','--binary','HEAD'));
  return {commit,dirty:!!status,stateSha256:stateId({commit,status,diff,untracked})};
}
export function strictEnvironment(){
  const env={...process.env};
  for(const k of Object.keys(env)){
    if(/^(TAURI_CONFIG|TAURI_ENV_.*|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|RUSTC|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|CARGO_TARGET_DIR|CARGO_BUILD_.*|CARGO_TARGET_.*|CARGO_PROFILE_.*|ESBUILD_BINARY_PATH|NODE_OPTIONS|NODE_PATH|VITE_.*|VODKA_BUILD_ID|VODKA_SOURCE_COMMIT|VODKA_LOCAL_QA_.*|NPM_CONFIG_.*|PNPM_.*)$/i.test(k))delete env[k];
  }
  return {...env,CI:'true',CARGO_NET_OFFLINE:'true',CARGO_TARGET_DIR:target,CARGO_PROFILE_DEV_DEBUG:'0',CARGO_PROFILE_TEST_DEBUG:'0',RUSTUP_AUTO_INSTALL:'0',COREPACK_ENABLE_NETWORK:'0',
    npm_config_offline:'true',npm_config_ignore_scripts:'true',NO_UPDATE_NOTIFIER:'1',NODE_DISABLE_COMPILE_CACHE:'1',VITE_CJS_IGNORE_WARNING:'true'};
}
export function pinTools(pnpm,env) {
  insist(process.platform==='win32' && process.arch==='x64' && process.versions.node==='26.5.0','Requires pinned Node 26.5.0 on x64 Windows');
  insist(pnpm && isAbsolute(pnpm),'Set REBIRTH_PNPM_JS or --pnpm to a local absolute path');
  const bund=basename(dirname(pnpm))==='dist'?resolve(pnpm):resolve(dirname(pnpm),'../dist/pnpm.mjs');
  insist(sha(read(bund))==='293dcced3c77f5a633352076fe4c9a768e60c6992ed58bc695b465f839fe9615','pnpm 11.21.0 bundle hash mismatch');
  // Use installed tools directly, never a downloader such as corepack, rustup install or npx.
  const rust=join(env.RUSTUP_HOME||join(homedir(),'.rustup'),'toolchains','1.98.1-'+triple,'bin');
  const cargo=join(rust,'cargo.exe'), rustc=join(rust,'rustc.exe');env.RUSTC=rustc; const pathKey=Object.keys(env).find(k=>k.toUpperCase()==='PATH')||'Path';env[pathKey]=rust+';'+(env[pathKey]||'');
  const rustv=call(rustc,['-vV'],{env}), cargov=call(cargo,['-V'],{env});
  insist(rustv.includes('commit-hash: 48a229ceaefd4985c50990b14116b6d856af0985') && rustv.includes('host: '+triple) && /^cargo 1\.98\.1 \(797e8a9bc /.test(cargov),'Rust toolchain differs from baseline');
  insist(call(process.execPath,[bund,'--version'],{env})==='11.21.0','pnpm version mismatch');
  // These are installed baseline tools, not a claim about linker tracing or independent builds.
  const vswhere=join(env['ProgramFiles(x86)'],'Microsoft Visual Studio','Installer','vswhere.exe');
  const vs=call(vswhere,['-latest','-products','*','-requires','Microsoft.VisualStudio.Component.VC.Tools.x86.x64','-property','installationPath'],{env});
  const msvc=read(join(vs,'VC','Auxiliary','Build','Microsoft.VCToolsVersion.default.txt'),'utf8').trim();
  insist(msvc==='14.44.35207','MSVC baseline changed: '+msvc);
  const link=join(vs,'VC','Tools','MSVC',msvc,'bin','Hostx64','x64','link.exe');
  const sdk='10.0.26100.0', rc=join(env['ProgramFiles(x86)'],'Windows Kits','10','bin',sdk,'x64','rc.exe');
  return {cargo,bund,record:{target:triple,node:process.version,nodeSha256:sha(read(process.execPath)),pnpm:'11.21.0',pnpmBundleSha256:sha(read(bund)),
    cargo:cargov,rustc:rustv,msvc,windowsSdkPresent:sdk,installedLinkSha256:sha(read(link)),installedRcSha256:sha(read(rc))}};
}
const frontendRoots=['package.json','pnpm-lock.yaml','pnpm-workspace.yaml','index.html','tsconfig.json'];
const frontendDirs=['public','src'];
// Enumerate the real files before reading them, require Git membership, and hash the
// exact byte buffers that will be written into the stage. Never copy an entire tree blindly.
export function frontendInputs(projectRoot) {
  const paths=[...frontendRoots,...frontendDirs].map(p=>'launcher/'+p);
  const list=args=>call('git',[...args,'-z','--',...paths],{cwd:projectRoot}).split('\0').filter(Boolean);
  const tracked=new Set(list(['ls-files','--cached']));
  const admitted=new Set([...tracked,...list(['ls-files','--others','--exclude-standard'])]);
  const ignored=list(['ls-files','--others','--ignored','--exclude-standard']);
  insist(!ignored.length,'Ignored build input under launcher/public or src: '+ignored[0]);
  for(const f of frontendRoots)insist(tracked.has('launcher/'+f),'Required frontend root input must be tracked: '+f);
  const files=[];
  function walk(file) {
    const path=verifyChild(projectRoot,join(projectRoot,file));
    const s=lstatSync(path);insist(!s.isSymbolicLink(),'Refusing frontend link: '+file);noRedirect(path);
    if(s.isDirectory()){for(const child of readdirSync(path))walk(file+'/'+child);return}
    insist(s.isFile() && admitted.has(file),'Unlisted frontend input: '+file);
    // Keep the receipt tied to the same byte snapshot used to stage the frontend.
    const bytes=read(path);files.push({path:file.slice('launcher/'.length),bytes,sha256:sha(bytes)});
  }
  paths.forEach(walk);files.sort((a,b)=>a.path<b.path?-1:a.path>b.path?1:0);
  for(const f of frontendRoots)insist(files.some(x=>x.path===f),'Missing frontend root file: '+f);
  return {files,sha256:stateId(files.map(f=>[f.path,f.sha256]))};
}
function stageFrontend(input,stage) {
  for(const f of input.files){
    const dest=verifyChild(stage,join(stage,f.path));
    mkdirSync(dirname(dest),{recursive:true});noRedirect(dirname(dest));writeFileSync(dest,f.bytes,{flag:'wx'});
  }
}
function treeHash(dir) {
  const files=[];
  function walk(d){for(const e of readdirSync(d,{withFileTypes:true}).sort((a,b)=>a.name<b.name?-1:1)){
    const p=join(d,e.name);noRedirect(p);
    if(e.isDirectory())walk(p);else {insist(e.isFile(),'Unexpected dist entry');files.push([relative(dir,p).split(sep).join('/'),sha(read(p))]);}
  }}walk(dir);insist(files.some(([p])=>p==='index.html'),'Missing frontend index.html');
  return {count:files.length,sha256:stateId(files)};
}
function run({mode,clean,pnpm,buildId,localQa}) {
  if(mode==='release')requireNeutralCheckoutPath(root,process.env.SystemRoot||process.env.SYSTEMROOT);
  noRedirect(launcher);noRedirect(native); if(!existsSync(target))mkdirSync(target); noRedirect(target);
  const env=strictEnvironment(), tools=pinTools(pnpm,env);
  const pinsNow=()=>readPins(Object.fromEntries(Object.keys(pins).map(p=>[p,read(join(root,p))])));
  const lock=pinsNow(), npmEntries=scanNpmLock(read(join(launcher,'pnpm-lock.yaml'),'utf8'));
  const metadata=JSON.parse(call(tools.cargo,['metadata','--locked','--offline','--format-version','1','--filter-platform',triple],{cwd:native,env}));
  const crates=inspectCrates(read(join(native,'Cargo.lock'),'utf8'),metadata.packages,join(env.CARGO_HOME||join(homedir(),'.cargo'),'registry','cache'));
  const source=sourceState(), input=frontendInputs(root);const pinPath=join(native,'src/updater/update-public-key.hex');
  if(localQa){
    noRedirect(pinPath);
    insist(mode==='qa'&&!clean&&validBuildId(localQa.id?.slice(3))&&localQa.id==='qa-'+localQa.id.slice(3)&&
      localQa.id.slice(3,15)===source.commit.slice(0,12)&&source.stateSha256===localQa.sourceStateSha256&&
      /^[0-9a-f]{64}$/.test(localQa.coreSha256)&&!read(pinPath,'utf8').trim(),
      'Local QA must match the actual developer source, core bytes and blank public pin');
  }
  if(mode==='release')noRedirect(pinPath);
  const pairedId=releaseBuildId(mode,buildId,source,mode==='release'?read(pinPath,'utf8'):'');
  const store=join(launcher,'.pnpm-store');noRedirect(store);
  let nativeTarget=target;
  if(clean){
    const fs=statfsSync(target,{bigint:true});insist(fs.bavail*fs.bsize>=32n*1024n**3n,'Clean native target needs at least 32 GiB free; no cache was removed');
    nativeTarget=mkdtempSync(join(target,'rebirth-clean-'+mode+'-'));env.CARGO_TARGET_DIR=nativeTarget;
  }
  const stage=mode==='check' ? mkdtempSync(join(target,'rebirth-stage-')) : join(target,'rebirth-stage-'+mode);
  // Stable asset path and exclusive creation: never consume/overwrite an old stage or race the same profile.
  if(mode!=='check')mkdirSync(stage);
  try {
    // No inherited .npmrc, package scripts/hooks, or prior node_modules from the project.
    stageFrontend(input,stage);
    call(process.execPath,[tools.bund,'install','--offline','--frozen-lockfile','--ignore-scripts','--store-dir',store,'--config.verify-store-integrity=true','--config.manage-package-manager-versions=false'],{cwd:stage,env,display:true});
    // Assert the hoisted install accounts for every link including target-specific dependencies.
    const installed=JSON.parse(read(join(stage,'node_modules','.modules.yaml'),'utf8'));
    insist(installed.packageManager==='pnpm@11.21.0' && installed.nodeLinker==='hoisted','Unexpected pnpm install metadata');
    const npmInstalled=Object.keys(installed.hoistedLocations||{});insist(npmInstalled.includes('@esbuild/win32-x64@0.28.2') && npmInstalled.includes('vite@7.3.8') && npmInstalled.includes('typescript@5.9.3'),'Incomplete Windows frontend dependency closure');
    const manifest={schema:1,product:'Vodka Rebirth Launcher',mode,buildId:pairedId,cleanNativeTarget:!!clean,source,tools:tools.record,locks:lock,crates,
      cargoProfile:{devDebug:0,testDebug:0,release:'Cargo release defaults'},frontend:{lockEntries:npmEntries,installedCount:npmInstalled.length,inputCount:input.files.length,inputSha256:input.sha256,install:'fresh, offline, frozen, lifecycle scripts disabled'}};
    if(mode!=='check'){
      call(process.execPath,[join(stage,'node_modules/typescript/bin/tsc'),'--noEmit'],{cwd:stage,env,display:true});
      call(process.execPath,[join(stage,'node_modules/vite/bin/vite.js'),'build'],{cwd:stage,env,display:true});
      const dist=join(stage,'dist');manifest.frontend.dist=treeHash(dist);
      const out=join(nativeTarget,mode==='qa'?'debug':mode);if(existsSync(out))noRedirect(out);
      const buildEnv={...env,TAURI_CONFIG:JSON.stringify({build:{frontendDist:relative(native,dist).split(sep).join('/')}}),VODKA_BUILD_ID:pairedId,
        VODKA_SOURCE_COMMIT:source.commit+(source.dirty?'-dirty':''),SOURCE_DATE_EPOCH:call('git',['show','-s','--format=%ct','HEAD'])};
      if(localQa){
        Object.assign(buildEnv,{VODKA_LOCAL_QA_ID:localQa.id,VODKA_LOCAL_QA_SOURCE_STATE:localQa.sourceStateSha256,
          VODKA_LOCAL_QA_CORE_SHA256:localQa.coreSha256});
        manifest.localQa={id:localQa.id,sourceStateSha256:localQa.sourceStateSha256,coreSha256:localQa.coreSha256};
      }
      call(tools.cargo,mode==='qa'?[...profileArgs('debug'),'--features','rebirth-local-qa','-j','3']:profileArgs(mode),{cwd:native,env:buildEnv,display:true});
      const exe=join(out,'vodka-rebirth-launcher.exe');noRedirect(exe);const bytes=read(exe);checkPE(bytes); if(mode==='release')verifyReleaseStamp(bytes,pairedId);
      manifest.binary={path:relative(root,exe).split(sep).join('/'),bytes:bytes.length,sha256:sha(bytes)};
    }
    insist(stateId(pinsNow())===stateId(lock),'Dependency inputs changed during verification');
    insist(frontendInputs(root).sha256===input.sha256,'Frontend source inputs changed during run; no manifest issued');
    insist(sourceState().stateSha256===source.stateSha256,'Source changed during run; no manifest issued');
    const reports=join(target,'rebirth-evidence');if(!existsSync(reports))mkdirSync(reports);noRedirect(reports);
    const filename=join(reports,mode+'-'+new Date().toISOString().replace(/[:.]/g,'-')+'.json');
    writeFileSync(filename,JSON.stringify(manifest,null,2)+'\n',{flag:'wx'});
    console.log('PASS '+mode+' | '+crates.verified+'/'+crates.locked+' cached Rust archives; '+crates.nativePackages+' required | '+npmInstalled.length+' frontend packages | '+relative(root,filename));
    if(manifest.binary)console.log(manifest.binary.sha256+'  '+manifest.binary.path);
    return manifest;
  } finally {
    cleanupStage(target,stage);
  }
}
/** Internal entry used only by the explicit local source-pair builder. */
export function buildLocalQaLauncher({pnpm,id,sourceStateSha256,coreSha256}){
  return run({mode:'qa',clean:false,pnpm,localQa:{id,sourceStateSha256,coreSha256}});
}
if(process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  try{run(parseArgs(process.argv.slice(2)))}catch(e){console.error('BUILD CHECK FAILED: '+e.message);process.exitCode=1}
}
