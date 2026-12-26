import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash, generateKeyPairSync, verify } from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync, readdirSync, rmSync, existsSync, linkSync, symlinkSync, realpathSync } from 'node:fs';
import { join, dirname, relative, sep } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { readPins, frontendInputs, stateId } from './build.mjs';
import { CORE_TOOL_PINS } from './core-build.mjs';
import { parseOfflineArgs, planReview, preflightRelease, writeUnsignedCandidate } from './release-offline.mjs';
import * as signer from './release-signing.mjs';

const sourceRoot=fileURLToPath(new URL('../../',import.meta.url));
const sha=b=>createHash('sha256').update(b).digest('hex');
const b=x=>Buffer.from(x);
const tag='v0.0.1', product='app.otormund.vodkarebirth', target='x86_64-pc-windows-msvc';
const repo='otormund/Vodka-Rebirth', pin='ab'.repeat(32);
const dxil=label=>Buffer.concat([Buffer.from('DXBC'),Buffer.alloc(28),Buffer.from(label)]);
const workerMarker='VODKA-REBIRTH-BOOTSTRAP-ENTRY:1;';
const protocolMarker='VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:1;';
const fakeHash='cd'.repeat(32);
const checks={bootstrap:true,update:true,recovery:true,receipt:true,health:true};
const launcherName='vodka-rebirth-launcher.exe';
const other='0123456789abcdef.pixel', shadow='191ecaed66eea3b1.compute';
const docs={
  LICENSE:'LICENSE','README.md':'README.md','CHANGELOG.md':'CHANGELOG.md',
  'licenses/Archivo-OFL.txt':'crates/larp-overlay/assets/OFL.txt',
  'licenses/D3D12MA-LICENSE.txt':'crates/larp-gpu/d3d12ma/LICENSE.txt',
  'licenses/D3D12MA-NOTICES.txt':'crates/larp-gpu/d3d12ma/NOTICES.txt',
  'licenses/NIS-LICENSE.txt':'crates/larp-gpu/src/nis/LICENSE.txt',
  'licenses/VI-Ultrawide-CREDITS.txt':'crates/larp-ultrawide/CREDITS.txt',
};
const lockNames=['launcher/pnpm-lock.yaml','launcher/src-tauri/Cargo.lock','launcher/pnpm-workspace.yaml'];
const rawJson=x=>b(JSON.stringify(x,null,2)+'\n');
function write(root,name,bytes){const dest=join(root,name);mkdirSync(dirname(dest),{recursive:true});writeFileSync(dest,bytes);}
function aggregate(entries,prefix=''){
  const h=createHash('sha256');
  for(const [name,bytes] of [...entries].sort(([a],[b])=>a<b?-1:a>b?1:0))h.update(name.slice(prefix.length)).update(Buffer.from([0])).update(Buffer.from(sha(bytes),'hex'));
  return h.digest('hex');
}
function pe(buildId,launcher,entry=true) {
  const image=Buffer.alloc(0x80+24+0xf0);
  image.write('MZ');image.writeUInt32LE(0x80,0x3c);image.write('PE\0\0',0x80);
  image.writeUInt16LE(0x8664,0x84);image.writeUInt16LE(1,0x86);image.writeUInt16LE(0xf0,0x94);image.writeUInt16LE(0x20b,0x98);
  const chunks=[image,b('VODKA-BUILD-ID:'+buildId+';'),b(product)];
  if(launcher){
    const resource=Buffer.alloc(24);
    [0xfeef04bd,0x10000,0,65536,0,65536].forEach((x,i)=>resource.writeUInt32LE(x,i*4));
    chunks.push(Buffer.from('VS_VERSION_INFO\0\0','utf16le'),resource,b(protocolMarker));
    if(entry)chunks.push(b(workerMarker));
  }
  return Buffer.concat(chunks);
}
function fixture(t,{blankPin=false,badCoreLock=false,publicPin=pin}={}) {
  const tempRoot=realpathSync.native(tmpdir());const temp=mkdtempSync(join(tempRoot,'rebirth-offline-fixture-'));
  t.after(()=>{const rel=relative(tempRoot,temp);assert.ok(rel.startsWith('rebirth-offline-fixture-')&&!rel.includes(sep));rmSync(temp,{recursive:true,force:true});});
  const checkout=join(temp,'public-source');mkdirSync(checkout);
  const git=(...args)=>execFileSync('git',args,{cwd:checkout,encoding:'utf8',windowsHide:true}).trim();
  git('init','-q');
  git('remote','add','origin','https://github.com/otormund/Vodka-Rebirth.git');
  const shaders=new Map([
    ['shader-replace/'+other+'.dxil',dxil('synthetic shader bytes')],
    ['shader-replace/'+other+'.views',b('synthetic annotation\n')],
    ['shader-replace/'+shadow+'.dxil',dxil('synthetic optimized shader')],
    ['shader-replace/nvidia-od/'+shadow+'.dxil',dxil('synthetic guarded shader')],
  ]);
  const shaderPin=aggregate(shaders,'shader-replace/');
  for(const name of Object.values(docs))write(checkout,name,b('tracked public fixture '+name+'\n'));
  write(checkout,'shaders/replace/'+other+'.hlsl',b('fixture source\n'));
  write(checkout,'shaders/replace/'+other+'.views',shaders.get('shader-replace/'+other+'.views'));
  write(checkout,'shaders/replace/'+shadow+'.hlsl',b('fixture source\n'));
  write(checkout,'shaders/replace/.gitattributes',b('*.views text eol=lf\n'));
  write(checkout,'crates/larp-gpu/src/retired_shaders.rs',b('const RETIRED: &[&str] = &["aaaaaaaaaaaaaaaa.compute"];\n'));
  write(checkout,'launcher/src-tauri/src/pcsetup.rs',b('const SHADER_PACK_SHA256: &str = "'+shaderPin+'";\n'));
  write(checkout,'launcher/src-tauri/src/updater/update-public-key.hex',b(blankPin?'':publicPin+'\n'));
  write(checkout,'launcher/package.json',rawJson({name:'vodka-rebirth-launcher',version:'0.0.1'}));
  write(checkout,'launcher/src-tauri/tauri.conf.json',rawJson({identifier:product,version:'0.0.1'}));
  write(checkout,'launcher/src-tauri/Cargo.toml',b('[package]\nname = "vodka-rebirth-launcher"\nversion = "0.0.1"\n'));
  for(const path of lockNames)write(checkout,path,readFileSync(join(sourceRoot,path)));
  write(checkout,'Cargo.lock',badCoreLock?b('version = 4\n'):readFileSync(join(sourceRoot,'Cargo.lock')));
  for(const path of ['launcher/index.html','launcher/tsconfig.json','launcher/src/a.ts','launcher/public/a.txt'])write(checkout,path,b('fixture input\n'));
  git('-c','core.autocrlf=false','add','.');
  git('-c','user.name=Fixture','-c','user.email=fixture@example.invalid','commit','-qm','synthetic fixture source');
  const commit=git('rev-parse','HEAD'),tree=git('rev-parse','HEAD^{tree}');
  const buildId=commit.slice(0,12)+'-20261225180000', publicPinSha256=sha(Buffer.from(publicPin,'hex'));
  const stage=join(temp,'rebirth-release-stage-'+buildId);mkdirSync(stage);
  const payload=new Map([['vodka.exe',pe(buildId,false)],[launcherName,pe(buildId,true)],...shaders]);
  const source={commit,dirty:false,stateSha256:stateId({commit,status:'',diff:sha(''),untracked:[]})};
  const tools={target,node:'v26.5.0',nodeSha256:CORE_TOOL_PINS.nodeSha256,cargo:'cargo 1.98.1 (797e8a9bc 2026-08-05)',rustc:'rustc 1.98.1\ncommit-hash: 48a229ceaefd4985c50990b14116b6d856af0985\nhost: x86_64-pc-windows-msvc\nrelease: 1.98.1',
    msvc:'14.44.35207',windowsSdkPresent:'10.0.26100.0',installedLinkSha256:CORE_TOOL_PINS.installedLinkSha256,installedRcSha256:CORE_TOOL_PINS.installedRcSha256};
  const artifact=(path,bytes)=>({path,bytes:bytes.length,sha256:sha(bytes)});
  const input=frontendInputs(checkout);
  const lockData=readFileSync(join(checkout,'Cargo.lock'));
  const sourcePaths=git('ls-tree','-r','--name-only','HEAD').split('\n').sort();
  const sourcePairs=sourcePaths.map(path=>[path,sha(execFileSync('git',['cat-file','blob',commit+':'+path],{cwd:checkout,windowsHide:true}))]);
  const core={schema:1,product:'Vodka Rebirth Core',mode:'release',buildId,cleanNativeTarget:true,source,publicPinSha256,
    tools:{...tools,...CORE_TOOL_PINS,git:'git version 2.56.1.windows.2'},locks:{'Cargo.lock':{sha256:sha(lockData),lfSha256:sha(lockData.toString('utf8').replace(/\r\n/g,'\n'))}},
    snapshot:{path:'target/rebirth-clean-release-fixture/snapshot',count:sourcePairs.length,sha256:stateId(sourcePairs)},crates:{locked:2,verified:2,nativePackages:1,absentOutsideNativeGraph:[],archivesSha256:fakeHash},
    binary:artifact('target/rebirth-clean-release-fixture/x86_64-pc-windows-msvc/release/vodka.exe',payload.get('vodka.exe')),
    shaders:{path:"target/rebirth-clean-release-fixture/shader-replace",count:shaders.size,sha256:shaderPin,files:[...shaders].sort(([a],[b])=>a<b?-1:a>b?1:0).map(([p,v])=>artifact(p,v))}};
  const launcher={schema:1,product:'Vodka Rebirth Launcher',mode:'release',buildId,cleanNativeTarget:true,source,
    tools:{...tools,node:'v26.5.0',nodeSha256:CORE_TOOL_PINS.nodeSha256,pnpm:'11.21.0',pnpmBundleSha256:'293dcced3c77f5a633352076fe4c9a768e60c6992ed58bc695b465f839fe9615'},
    locks:readPins(Object.fromEntries(lockNames.map(name=>[name,readFileSync(join(checkout,name))]))),
    crates:{locked:4,verified:4,nativePackages:2,absentOutsideNativeGraph:[]},
    cargoProfile:{devDebug:0,testDebug:0,release:'Cargo release defaults'},
    frontend:{lockEntries:1,installedCount:1,inputCount:input.files.length,inputSha256:input.sha256,install:'fresh, offline, frozen, lifecycle scripts disabled',dist:{count:1,sha256:fakeHash}},
    binary:artifact('launcher/src-tauri/target/rebirth-clean-release-fixture/release/'+launcherName,payload.get(launcherName))};
  const worker={schema:1,kind:'rebirth-worker-offline-validation',source_commit:commit,source_tree:tree,build_id:buildId,
    launcher_sha256:sha(payload.get(launcherName)),scope:'synthetic-fixtures',result:'passed',checks};
  let review,reviewBytes;
  function refresh() {
    for(const [path,bytes] of payload)write(stage,path,bytes);
    const coreBytes=rawJson(core),launchBytes=rawJson(launcher),workerBytes=rawJson(worker);
    write(stage,'core-build.json',coreBytes);write(stage,'launcher-build.json',launchBytes);write(stage,'worker-validation.json',workerBytes);
    review={schema:1,kind:'rebirth-release-review',product,repository:repo,target,tag,build_id:buildId,source_commit:commit,source_tree:tree,public_pin_sha256:publicPinSha256,
      core_receipt_sha256:sha(coreBytes),launcher_receipt_sha256:sha(launchBytes),worker_evidence_sha256:sha(workerBytes),payload_sha256:aggregate(payload)};
    reviewBytes=rawJson(review);write(stage,'release-review.json',reviewBytes);
  }
  refresh();
  const opts=()=>({checkout,stage,tag,buildId,reviewSha256:sha(reviewBytes)});
  return {temp,checkout,git,commit,tree,buildId,stage,payload,core,launcher,worker,refresh,opts,
    out:join(temp,'rebirth-release-unsigned-'+buildId)};
}

test('CLI admits explicit unsigned preflight/package only, rejects credential, force and release shortcuts',()=>{
  const args=['--tag',tag,'--build-id','123456789abc-20261225180000','--stage',join(realpathSync.native(tmpdir()),'rebirth-release-stage-123456789abc-20261225180000'),'--review-sha256',fakeHash];
  assert.equal(parseOfflineArgs(['preflight',...args]).mode,'preflight');
  assert.equal(parseOfflineArgs(['package',...args,'--out',join(realpathSync.native(tmpdir()),'rebirth-release-unsigned-123456789abc-20261225180000')]).mode,'package');
  for(const argv of [[],['sign',...args],['package',...args],['preflight',...args,'--out','other'],['preflight',...args,'--force'],
    ['preflight',...args,'--key','fake'],['preflight',...args,'--tag',tag],['preflight',...args.slice(0,-2)]])assert.throws(()=>parseOfflineArgs(argv));
});

test('exact clean synthetic public checkout+stage preflight emits four unsigned assets exclusively and copies exact launcher as helper',t=>{
  const f=fixture(t);
  const prepared=preflightRelease(f.opts());
  assert.equal(prepared.summary.build_id,f.buildId);
  assert.equal(prepared.summary.source_commit,f.commit);
  assert.equal(prepared.summary.signatures_present,false);
  assert.equal(prepared.summary.release_ready,false);
  assert.equal(existsSync(f.out),false);
  writeUnsignedCandidate(prepared,f.out);
  assert.deepEqual(readdirSync(join(f.out,'assets')).sort(),[
    'vodka-rebirth-win64.zip','rebirth-update.json','vodka-rebirth-bootstrap.exe','rebirth-bootstrap.json',
  ].sort());
  assert.deepEqual(readFileSync(join(f.out,'assets/vodka-rebirth-bootstrap.exe')),f.payload.get(launcherName));
  const manifest=JSON.parse(readFileSync(join(f.out,'assets/rebirth-update.json')));
  const helper=JSON.parse(readFileSync(join(f.out,'assets/rebirth-bootstrap.json')));
  assert.equal(manifest.build_id,f.buildId);
  assert.equal(manifest.archive.sha256,sha(readFileSync(join(f.out,'assets/vodka-rebirth-win64.zip'))));
  assert.equal(helper.helper.sha256,sha(f.payload.get(launcherName)));
  assert.equal(manifest.files.find(x=>x.path==='README.md').sha256,sha(b('tracked public fixture README.md\n')));
  const evidence=JSON.parse(readFileSync(join(f.out,'candidate.json')));
  assert.equal(evidence.review_sha256,f.opts().reviewSha256);
  assert.equal(evidence.release_ready,false);
  assert.throws(()=>writeUnsignedCandidate(prepared,f.out),/exist|exclusive/i);
  assert.deepEqual(readdirSync(f.out).sort(),['assets','candidate.json']);
});

test('preflight denies extra/linked/tampered stage members and mismatched explicit review digest',t=>{
  const f=fixture(t);
  assert.throws(()=>preflightRelease({...f.opts(),reviewSha256:'0'.repeat(64)}),/review/i);
  write(f.stage,'user.save',b('not read'));
  assert.throws(()=>preflightRelease(f.opts()),/inventory|unexpected/i);
  rmSync(join(f.stage,'user.save'));
  const aliasParent=join(f.temp,'alias-parent');mkdirSync(aliasParent);
  const aliasStage=join(aliasParent,'rebirth-release-stage-'+f.buildId);symlinkSync(f.stage,aliasStage,'junction');
  assert.throws(()=>preflightRelease({...f.opts(),stage:aliasStage}),/link|redirect/i);
  rmSync(aliasStage);
  const alias=join(f.temp,'linked-fixture');linkSync(join(f.stage,'vodka.exe'),alias);
  assert.throws(()=>preflightRelease(f.opts()),/link/i);rmSync(alias);
  write(f.stage,'vodka.exe',b('tampered'));
  assert.throws(()=>preflightRelease(f.opts()),/payload|hash|receipt|digest/i);
});

test('preflight blocks pre-worker launcher, stale/dirty receipts and absent real review gate even if stage hashes were refreshed',t=>{
  const f=fixture(t);
  f.payload.set(launcherName,pe(f.buildId,true,false));
  const launch=f.payload.get(launcherName);
  f.launcher.binary.bytes=launch.length;f.launcher.binary.sha256=sha(launch);f.worker.launcher_sha256=sha(launch);f.refresh();
  assert.throws(()=>preflightRelease(f.opts()),/entry|worker|bootstrap/i);
  f.payload.set(launcherName,pe(f.buildId,true));
  const good=f.payload.get(launcherName);
  f.launcher.binary.bytes=good.length;f.launcher.binary.sha256=sha(good);f.worker.launcher_sha256=sha(good);
  f.core.source={...f.core.source,dirty:true};f.refresh();
  assert.throws(()=>preflightRelease(f.opts()),/core|dirty|source/i);
  f.core.source=f.launcher.source;const snapshot=f.core.snapshot.sha256;f.core.snapshot.sha256=fakeHash;f.refresh();
  assert.throws(()=>preflightRelease(f.opts()),/snapshot/i);f.core.snapshot.sha256=snapshot;
  f.core.tools.dxcSha256=fakeHash;f.refresh();
  assert.throws(()=>preflightRelease(f.opts()),/pinned|tool/i);f.core.tools.dxcSha256=CORE_TOOL_PINS.dxcSha256;
  f.worker.result='failed';f.refresh();
  assert.throws(()=>preflightRelease(f.opts()),/worker|review/i);
});

test('preflight refuses private, dirty, non-owner and unconfigured checkouts',t=>{
  const f=fixture(t);
  write(f.checkout,'README.md',b('dirty fixture'));
  assert.throws(()=>preflightRelease(f.opts()),/clean|dirty/i);
  f.git('restore','README.md');
  f.git('remote','set-url','origin','https://github.com/someone/untrusted.git');
  assert.throws(()=>preflightRelease(f.opts()),/repository|origin/i);
  f.git('remote','set-url','origin','https://github.com/otormund/Vodka-Rebirth.git');
  write(f.checkout,'docs/rebirth/private.md',b('fixture private'));
  f.git('add','docs/rebirth/private.md');f.git('-c','user.name=Fixture','-c','user.email=fixture@example.invalid','commit','-qm','private fixture');
  assert.throws(()=>preflightRelease(f.opts()),/public|private/i);
  const unconfigured=fixture(t,{blankPin:true});
  assert.throws(()=>preflightRelease(unconfigured.opts()),/signing|pin|key/i);
  const wrongLock=fixture(t,{badCoreLock:true});assert.throws(()=>preflightRelease(wrongLock.opts()),/core Cargo.lock pin/i);
});

test('write cannot accept forged preflight, overlapping destination or changed checkout after verification',t=>{
  const f=fixture(t);
  assert.throws(()=>writeUnsignedCandidate({summary:{}},f.out),/preflight|verified/i);
  const prepared=preflightRelease(f.opts());
  assert.throws(()=>writeUnsignedCandidate(prepared,join(f.stage,'rebirth-release-unsigned-'+f.buildId)),/outside|overlap|isolated/i);
  write(f.stage,'vodka.exe',b('changed after preflight'));
  assert.throws(()=>writeUnsignedCandidate(prepared,f.out),/payload|hash|receipt|digest/i);
  f.refresh();
  write(f.checkout,'README.md',b('changed after preflight'));
  assert.throws(()=>writeUnsignedCandidate(prepared,f.out),/clean|dirty|source/i);
  assert.equal(existsSync(f.out),false);
});

test('review-plan emits exact proposed review metadata and hash without writing or approving a file',t=>{
  const f=fixture(t);
  const reviewPath=join(f.stage,'release-review.json'),expected=readFileSync(reviewPath);
  rmSync(reviewPath);
  const {reviewSha256,...args}=f.opts();
  const requested=planReview(args);
  assert.deepEqual(requested.raw,expected);
  assert.equal(requested.reviewSha256,reviewSha256);
  assert.equal(existsSync(reviewPath),false);
  assert.throws(()=>preflightRelease(f.opts()),/inventory|missing/i);
  const cliArgs=['--tag',tag,'--build-id',f.buildId,'--stage',f.stage];
  assert.equal(parseOfflineArgs(['review-plan',...cliArgs]).mode,'review-plan');
  assert.throws(()=>parseOfflineArgs(['review-plan',...cliArgs,'--review-sha256',reviewSha256]));
  assert.throws(()=>parseOfflineArgs(['review-plan',...cliArgs,'--out',f.out]));
  // Simulate an independent reviewer explicitly preserving exact proposal bytes.
  writeFileSync(reviewPath,requested.raw,{flag:'wx'});
  assert.equal(preflightRelease(f.opts()).summary.review_sha256,reviewSha256);
  assert.throws(()=>planReview(args),/inventory|unexpected/i);
});

test('fresh verified shader aggregate may differ from the historical upstream pack pin, but exact receipt and sidecar still bind every byte',t=>{
  const f=fixture(t);
  const historical=f.core.shaders.sha256;
  const member='shader-replace/'+other+'.dxil';
  const newBytes=dxil('newly compiled synthetic shader output');
  const updateReceipt=()=>{
    const shaders=[...f.payload].filter(([path])=>path.startsWith('shader-replace/')).sort(([a],[b])=>a<b?-1:a>b?1:0);
    f.core.shaders.sha256=aggregate(shaders,'shader-replace/');
    f.core.shaders.files=shaders.map(([path,bytes])=>({path,bytes:bytes.length,sha256:sha(bytes)}));
    f.refresh();
  };
  f.payload.set(member,newBytes);
  updateReceipt();
  assert.notEqual(f.core.shaders.sha256,historical);
  assert.ok(readFileSync(join(f.checkout,'launcher/src-tauri/src/pcsetup.rs'),'utf8').includes(historical));
  const prepared=preflightRelease(f.opts());
  writeUnsignedCandidate(prepared,f.out);
  const manifest=JSON.parse(readFileSync(join(f.out,'assets/rebirth-update.json')));
  assert.equal(manifest.files.find(x=>x.path===member).sha256,sha(newBytes));

  const reviewed=f.core.shaders.sha256;
  f.core.shaders.sha256=historical;f.refresh();
  assert.throws(()=>preflightRelease(f.opts()),/shader.*(fingerprint|receipt|aggregate)|aggregate/i);
  f.core.shaders.sha256=reviewed;
  f.payload.set(member,dxil('altered staged DXIL without new receipt'));f.refresh();
  assert.throws(()=>preflightRelease(f.opts()),/shader member receipt/i);

  f.payload.set(member,newBytes);
  f.payload.set('shader-replace/'+other+'.views',b('changed annotation'));
  updateReceipt(); // even a new matching aggregate cannot authorize changed source declarations
  assert.throws(()=>preflightRelease(f.opts()),/shader declaration.*committed source/i);
});

function signingFixture(t) {
  // All secret material here is disposable, synthetic and never the owner key.
  const key=generateKeyPairSync('ed25519');
  const publicPin=key.publicKey.export({type:'spki',format:'der'}).subarray(-32).toString('hex');
  const f=fixture(t,{publicPin});
  const passphrase=b('fixture passphrase not a real credential');
  const keyDir=join(f.temp,'fixture-key-store');
  mkdirSync(keyDir);
  const keyFile=join(keyDir,'fixture.pem');
  const encrypted=key.privateKey.export({type:'pkcs8',format:'pem',cipher:'aes-256-cbc',passphrase});
  writeFileSync(keyFile,encrypted,{flag:'wx'});
  writeUnsignedCandidate(preflightRelease(f.opts()),f.out);
  const signOut=join(f.temp,'rebirth-release-signed-'+f.buildId);
  const args=()=>({...f.opts(),candidate:f.out,out:signOut,keyFile});
  return {...f,key,keyFile,encrypted,passphrase,signOut,args};
}

test('production signer reauthenticates the reviewed candidate and writes exactly six detached-signed assets',t=>{
  const f=signingFixture(t);
  const signed=signer.signReviewedCandidate(f.args(),Buffer.from(f.passphrase));
  const expected=['vodka-rebirth-win64.zip','rebirth-update.json','rebirth-update.sig','vodka-rebirth-bootstrap.exe','rebirth-bootstrap.json','rebirth-bootstrap.sig'].sort();
  assert.deepEqual(readdirSync(f.signOut).sort(),expected);
  for(const name of expected.filter(name=>!name.endsWith('.sig'))) {
    assert.deepEqual(readFileSync(join(f.signOut,name)),readFileSync(join(f.out,'assets',name)),name);
  }
  for(const stem of ['rebirth-update','rebirth-bootstrap']) {
    const raw=readFileSync(join(f.signOut,stem+'.json'));
    const signature=readFileSync(join(f.signOut,stem+'.sig'));
    assert.equal(signature.length,64);
    assert.ok(verify(null,raw,f.key.publicKey,signature));
    assert.ok(!verify(null,Buffer.concat([raw,b(' ')]),f.key.publicKey,signature));
  }
  assert.equal(signed.signatures_present,true);
  assert.equal(signed.release_ready,false,'signing is not live installation QA or publication');
  assert.equal(signed.review_sha256,f.opts().reviewSha256);
  assert.deepEqual(signed.assets.map(x=>x.path).sort(),expected);
  assert.ok(signed.assets.every(x=>sha(readFileSync(join(f.signOut,x.path)))===x.sha256));
  const before=readFileSync(join(f.signOut,'rebirth-update.sig'));
  assert.throws(()=>signer.signReviewedCandidate(f.args(),Buffer.from(f.passphrase)),/exist|exclusive/i);
  assert.deepEqual(readFileSync(join(f.signOut,'rebirth-update.sig')),before);
});

test('production signing refuses changed staging/source, unsigned asset, candidate record or extra inventory before output',t=>{
  const f=signingFixture(t);
  const invoke=()=>signer.signReviewedCandidate(f.args(),Buffer.from(f.passphrase));
  const reject=(change,restore,pattern)=>{change(); assert.throws(invoke,pattern); assert.equal(existsSync(f.signOut),false); restore();};
  const asset=join(f.out,'assets/rebirth-update.json');
  const raw=readFileSync(asset);
  reject(()=>writeFileSync(asset,Buffer.concat([raw,b(' ')])),()=>writeFileSync(asset,raw),/candidate|asset|differ/i);
  const summary=join(f.out,'candidate.json'),record=readFileSync(summary);
  reject(()=>writeFileSync(summary,Buffer.concat([record,b(' ')])),()=>writeFileSync(summary,record),/candidate|record|differ/i);
  const extra=join(f.out,'assets','unexpected.sig');
  reject(()=>writeFileSync(extra,b('unexpected')),()=>rmSync(extra),/inventory|unexpected/i);
  const old=readFileSync(join(f.stage,'vodka.exe'));
  reject(()=>writeFileSync(join(f.stage,'vodka.exe'),b('changed staged core')),()=>writeFileSync(join(f.stage,'vodka.exe'),old),/receipt|digest|payload|hash/i);
  reject(()=>writeFileSync(join(f.checkout,'README.md'),b('dirty source')),()=>f.git('restore','README.md'),/dirty|clean/i);
  assert.equal(existsSync(f.signOut),false);
});

test('production signer rejects wrong decryption, unencrypted/non-Ed25519 or unrelated key and unsafe key paths',t=>{
  const f=signingFixture(t);
  const invoke=(opts=f.args(),pass=Buffer.from(f.passphrase))=>signer.signReviewedCandidate(opts,pass);
  const reject=(action,pattern)=>{assert.throws(action,pattern);assert.equal(existsSync(f.signOut),false)};
  reject(()=>invoke(f.args(),b('wrong fixture passphrase')),/decrypt|passphrase|key/i);
  const unrelated=generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem',cipher:'aes-256-cbc',passphrase:f.passphrase});
  writeFileSync(f.keyFile,unrelated);
  reject(()=>invoke(),/pin|match/i);
  writeFileSync(f.keyFile,f.key.privateKey.export({type:'pkcs8',format:'pem'}));
  reject(()=>invoke(),/encrypted|PKCS/i);
  // OpenSSL's generic PEM decoder accepts plaintext PKCS#8 with a fake encrypted label. Reject structurally.
  writeFileSync(f.keyFile,f.key.privateKey.export({type:'pkcs8',format:'pem'}).replaceAll('PRIVATE KEY','ENCRYPTED PRIVATE KEY'));
  reject(()=>invoke(),/encrypted|PKCS/i);
  writeFileSync(f.keyFile,f.encrypted+f.encrypted);
  reject(()=>invoke(),/encrypted|PKCS/i);
  const wrongType=generateKeyPairSync('ec',{namedCurve:'prime256v1'}).privateKey.export({type:'pkcs8',format:'pem',cipher:'aes-256-cbc',passphrase:f.passphrase});
  writeFileSync(f.keyFile,wrongType);
  reject(()=>invoke(),/Ed25519/i);
  writeFileSync(f.keyFile,f.encrypted);
  const linked=join(dirname(f.keyFile),'linked.pem');linkSync(f.keyFile,linked);
  reject(()=>invoke(),/link/i);rmSync(linked);
  const repoDir=join(f.temp,'different-repo');mkdirSync(repoDir);mkdirSync(join(repoDir,'.git'));
  const repoKey=join(repoDir,'fixture.pem');writeFileSync(repoKey,f.encrypted);
  reject(()=>invoke({...f.args(),keyFile:repoKey}),/repository|checkout|Git/i);
  const logDir=join(f.temp,'logs');mkdirSync(logDir);
  const logKey=join(logDir,'fixture.pem');writeFileSync(logKey,f.encrypted);
  reject(()=>invoke({...f.args(),keyFile:logKey}),/log|key/i);
  reject(()=>invoke({...f.args(),out:join(f.stage,'rebirth-release-signed-'+f.buildId)}),/outside|overlap|isolated/i);
  assert.equal(existsSync(f.signOut),false);
});

test('signing argument grammar accepts exact reviewed candidate only, never a key or passphrase argument',t=>{
  const f=signingFixture(t);
  const args=['sign','--tag',tag,'--build-id',f.buildId,'--stage',f.stage,'--review-sha256',f.opts().reviewSha256,'--candidate',f.out,'--out',f.signOut];
  const expected=signer.parseSigningArgs(args);
  assert.equal(expected.buildId,f.buildId);
  assert.equal(expected.candidate,f.out);
  assert.equal(expected.reviewSha256,f.opts().reviewSha256);
  for(const extra of [['--key',f.keyFile],['--passphrase','fixture'],['--force'],['--tag',tag]]) {
    assert.throws(()=>signer.parseSigningArgs([...args,...extra]),/argument|unknown|invalid|duplicate/i);
  }
  assert.throws(()=>signer.parseSigningArgs(args.slice(0,-2)),/output|argument|out/i);
  const cli=fileURLToPath(new URL('./release-signing.mjs',import.meta.url));
  const result=spawnSync(process.execPath,[cli,...args],{cwd:sourceRoot,encoding:'utf8',input:'fixture secret\n'});
  assert.notEqual(result.status,0);
  assert.match(result.stderr,/interactive local terminal/i);
  assert.ok(!result.stderr.includes('fixture secret'));
  assert.equal(existsSync(f.signOut),false);
});
