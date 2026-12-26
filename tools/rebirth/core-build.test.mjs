import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {mkdtempSync, mkdirSync, writeFileSync, readFileSync, readdirSync, rmSync, realpathSync, existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve,dirname,relative,sep} from 'node:path';
import {
  parseCoreArgs, validateCheckout, parseGitTree, decodeGitBatch, lockedRegistryEntries,
  readRegistryInputs, stageRegistryInputs, verifyLockBytes, shaderPackFingerprint,
  verifyCompiledShaders, coreBuildArgs, makeCoreReceipt, strictCoreEnvironment, CORE_TOOL_PINS, requireNeutralCheckoutPath, verifyCoreToolReceipt,
} from './core-build.mjs';

const sha=b=>createHash('sha256').update(b).digest('hex');
const hash=(bytes)=>createHash('sha1').update(Buffer.from('blob '+bytes.length+'\0')).update(bytes).digest('hex');
const commit='abcdef123456'+'a'.repeat(28), id='abcdef123456-20261225123456';
const pin='ab'.repeat(32)+'\n';
const same=()=>({commit,status:'',diff:'',untracked:[],origin:'https://github.com/otormund/Vodka-Rebirth.git',pin});
const args=()=>parseCoreArgs(['release','--reviewed-commit',commit,'--build-id',id]);

test('Visual Studio locator is pinned to the exact reviewed SHA-256',()=>{
  const source=readFileSync(new URL('./core-build.mjs',import.meta.url),'utf8');
  const pin=/sha\(readPlain\(vswhere,16\*1024\*1024\)\)===\s*'([a-f0-9]+)','Visual Studio locator hash mismatch'/.exec(source)?.[1];
  assert.match(pin,/^[a-f0-9]{64}$/);
  assert.equal(pin,'c54f3b7c9164ea9a0db8641e81ecdda80c2664ef5a47c4191406f848cc07c662');
});

test('core command accepts only explicit clean reviewed release or read-only preflight arguments',()=>{
  assert.deepEqual(args(),{mode:'release',reviewedCommit:commit,buildId:id});
  assert.equal(parseCoreArgs(['preflight','--build-id',id,'--reviewed-commit',commit]).mode,'preflight');
  for(const bad of [[],['release'],['release','--build-id',id],['debug','--build-id',id,'--reviewed-commit',commit],
    ['release','--reviewed-commit',commit,'--build-id',id,'--features','rebirth-playtest'],
    ['release','--reviewed-commit',commit,'--build-id',id,'--build-id',id],
    ['release','--reviewed-commit',commit,'--build-id','abcdef123456-20260230000000']]) assert.throws(()=>parseCoreArgs(bad));
  assert.deepEqual(coreBuildArgs(),['build','--locked','--offline','--release','-j','3','-p','larp','--bin','vodka','--target','x86_64-pc-windows-msvc']);
});

test('preflight refuses dirty, unreviewed, wrong remote, blank or invalid signing pin',()=>{
  const result=validateCheckout(args(),same());
  assert.equal(result.source.commit,commit);
  assert.equal(result.source.dirty,false);
  assert.equal(result.publicPinSha256,sha(Buffer.from(pin.trim(),'hex')));
  for(const bad of [{status:' M README.md'},{diff:'diff'},{untracked:['extra']},{commit:'b'.repeat(40)},
      {origin:'https://example.invalid/fake.git'},{pin:''},{pin:'0'.repeat(64)},{pin:'AB'.repeat(32)}]){
    assert.throws(()=>validateCheckout(args(),{...same(),...bad}));
  }
  const raw=Buffer.from('lock\n'); assert.deepEqual(verifyLockBytes(raw,raw,sha(raw)),{sha256:sha(raw),lfSha256:sha(raw)});
  assert.throws(()=>verifyLockBytes(raw,Buffer.from('lock\r\n'),sha(raw)));
  assert.throws(()=>verifyLockBytes(raw,raw,'0'.repeat(64)));
});

test('immutable Git blobs are validated, bounded and reject paths, links or Windows aliases',()=>{
  const bytes=Buffer.from('hello\n'), oid=hash(bytes);
  const row=(p,mode='100644',kind='blob')=>mode+' '+kind+' '+oid+'\t'+p+'\0';
  const tree=parseGitTree(row('src/a.rs')+row('Cargo.lock'),'sha1');
  const batch=Buffer.concat([Buffer.from(oid+' blob '+bytes.length+'\n'),bytes,Buffer.from('\n'),Buffer.from(oid+' blob '+bytes.length+'\n'),bytes,Buffer.from('\n')]);
  assert.deepEqual(decodeGitBatch(tree,batch,'sha1').map(x=>[x.path,x.sha256]),[['src/a.rs',sha(bytes)],['Cargo.lock',sha(bytes)]]);
  for(const name of ['../a','/root','x\\a','x:alt','CON.txt','dir/a.','dir/..','a/.git/config','X/../bad','a//b']) assert.throws(()=>parseGitTree(row(name),'sha1'));
  assert.throws(()=>parseGitTree(row('x','120000'),'sha1'));
  assert.throws(()=>parseGitTree(row('x','160000','commit'),'sha1'));
  assert.throws(()=>parseGitTree(row('A/b')+row('a/c'),'sha1'));
  assert.throws(()=>parseGitTree(row('a')+row('a/b'),'sha1'));
  assert.throws(()=>decodeGitBatch(tree,Buffer.concat([batch,Buffer.from('extra')]),'sha1'));
  const poisoned=Buffer.from(batch);poisoned[poisoned.indexOf(bytes)]=0;assert.throws(()=>decodeGitBatch(tree,poisoned,'sha1'));
});

const lock=(name,version,bytes,source='registry+https://github.com/rust-lang/crates.io-index')=>(
  '[[package]]\nname = "'+name+'"\nversion = "'+version+'"\nsource = "'+source+'"\nchecksum = "'+sha(bytes)+'"\n');
test('fresh Cargo home receives only verified lock archives and matching sparse metadata',()=>{
  const bytes=Buffer.from('synthetic crate archive');
  const lockText=lock('fixture','1.0.0',bytes)+lock('unused','2.0.0',Buffer.from('absent'));
  const entries=lockedRegistryEntries(lockText);
  assert.equal(entries.length,2);
  assert.throws(()=>lockedRegistryEntries(lock('fixture','1.0.0',bytes,'git+https://example.invalid/repo')));
  assert.throws(()=>lockedRegistryEntries(lockText+lock('fixture','1.0.0',bytes)));
  const root=mkdtempSync(join(tmpdir(),'rebirth-core-recipe-'));
  try {
    const reg='index.crates.io-1949cf8c6b5b557f';
    const input=join(root,'input'), output=join(root,'output');
    const cache=join(input,'registry','cache',reg), index=join(input,'registry','index',reg);
    mkdirSync(cache,{recursive:true});mkdirSync(join(index,'.cache','fi','xt'),{recursive:true});
    mkdirSync(join(index,'.cache','un','us'),{recursive:true});
    writeFileSync(join(index,'config.json'),JSON.stringify({dl:'https://static.crates.io/crates',api:'https://crates.io'}));
    writeFileSync(join(index,'.cache','fi','xt','fixture'),'index fixture');
    writeFileSync(join(index,'.cache','un','us','unused'),'index unused');
    writeFileSync(join(cache,'fixture-1.0.0.crate'),bytes);writeFileSync(join(cache,'unlisted-3.0.0.crate'),'not in lock');
    // Global config and extracted source are never copied.
    mkdirSync(join(input,'registry','src'),{recursive:true});writeFileSync(join(input,'config.toml'),'malicious config fixture');
    const inputs=readRegistryInputs(input,entries);
    assert.equal(inputs.verified,1);assert.deepEqual(inputs.missing,['unused@2.0.0']);
    stageRegistryInputs(output,inputs);
    assert.deepEqual(readdirSync(join(output,'registry','cache',reg)),['fixture-1.0.0.crate']);
    assert.deepEqual(readFileSync(join(output,'registry','cache',reg,'fixture-1.0.0.crate')),bytes);
    assert.ok(!existsSync(join(output,'registry','src'))&&!existsSync(join(output,'config.toml')));
    assert.throws(()=>stageRegistryInputs(output,inputs));
    writeFileSync(join(cache,'fixture-1.0.0.crate'),'wrong');assert.throws(()=>readRegistryInputs(input,entries));
  } finally {
    // Only remove this uniquely created fixture under the known temporary parent.
    const parent=realpathSync(tmpdir()), actual=realpathSync(root);
    assert.equal(dirname(actual).toLowerCase(),parent.toLowerCase());assert.ok(actual.startsWith(parent+sep)||actual.toLowerCase().startsWith(parent.toLowerCase()+sep));
    rmSync(root,{recursive:true});
  }
});

const stem='191ecaed66eea3b1.compute', retired='ffffffffffffffff.pixel';
const retiredSource='const RETIRED: &[&str] = &["'+retired+'"];';
const tracked=new Map([
  ['shaders/replace/'+stem+'.hlsl',Buffer.from('source')],
  ['shaders/replace/'+stem+'.views',Buffer.from('view')],
  ['shaders/replace/'+retired+'.hlsl',Buffer.from('retired')],
]);
const dxil=marker=>Buffer.concat([Buffer.from('DXBC'),Buffer.alloc(28,marker)]);
const compiled=()=>new Map([
  ['shader-replace/'+stem+'.dxil',dxil(1)],
  ['shader-replace/'+stem+'.views',Buffer.from('view')],
  ['shader-replace/'+retired+'.dxil',dxil(3)],
  ['shader-replace/nvidia-od/'+stem+'.dxil',dxil(2)],
]);
test('fresh compiled inventory derives its digest from exact outputs, sidecars and NVIDIA variant, not a historical pin',()=>{
  const all=compiled(), shipped=new Map([...all].filter(([p])=>!p.includes(retired)));
  const expected=shaderPackFingerprint(shipped);
  const valid=verifyCompiledShaders(tracked,retiredSource,all);
  assert.equal(valid.files.length,3);assert.equal(valid.sha256,expected);
  // A new compilation may produce different valid DXIL bytes; the signed
  // release binds those actual bytes rather than an earlier release hash.
  const newer=compiled();newer.set('shader-replace/'+stem+'.dxil',dxil(8));
  const updated=verifyCompiledShaders(tracked,retiredSource,newer);
  assert.notEqual(updated.sha256,valid.sha256);
  assert.equal(updated.sha256,shaderPackFingerprint(new Map([...newer].filter(([p])=>!p.includes(retired)))));
  assert.notEqual(updated.files.find(f=>f.path==='shader-replace/'+stem+'.dxil').sha256,
    valid.files.find(f=>f.path==='shader-replace/'+stem+'.dxil').sha256);
  for(const mutation of [
    m=>m.set('shader-replace/unlisted.dxil',dxil(9)),m=>m.delete('shader-replace/nvidia-od/'+stem+'.dxil'),
    m=>m.delete('shader-replace/'+retired+'.dxil'),
    m=>m.set('shader-replace/'+stem+'.dxil',Buffer.from('invalid')),
    m=>m.set('shader-replace/'+stem+'.views',Buffer.from('wrong')),
    m=>m.set('shader-replace/nvidia-od/'+stem+'.dxil',dxil(1))
  ]) {const m=compiled();mutation(m);assert.throws(()=>verifyCompiledShaders(tracked,retiredSource,m));}
});

test('explicit build environment never inherits wrappers, flags, proxy, config or arbitrary DXC',()=>{
  const fake={path:'poison',PATH:'poison',RUSTFLAGS:'-bad',DXC:'other.exe',CARGO_HOME:'old',CARGO_NET_OFFLINE:'false',CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER:'bad',HTTPS_PROXY:'proxy'};
  const p={system:'C:\\Windows',temp:'C:\\fresh\\tmp',cargoHome:'C:\\fresh\\cargo-home',target:'C:\\fresh',dxc:'C:\\sdk\\dxc.exe',
    rust:'C:\\rust',msvcBin:'C:\\vs\\bin',sdkBin:'C:\\sdk',link:'C:\\vs\\bin\\link.exe',cl:'C:\\vs\\bin\\cl.exe',lib:'C:\\vs\\bin\\lib.exe',
    include:['C:\\vs\\include'],libDirs:['C:\\vs\\lib'],msvcRoot:'C:\\vs',sdkRoot:'C:\\sdk'};
  const env=strictCoreEnvironment(p,id,commit,'1234567890');
  for(const key of Object.keys(fake).filter(k=>!['PATH','CARGO_HOME','DXC','CARGO_NET_OFFLINE','CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER'].includes(k))) assert.ok(!(key in env));
  assert.equal(env.CARGO_HOME,p.cargoHome);assert.equal(env.DXC,p.dxc);assert.equal(env.CARGO_NET_OFFLINE,'true');
  assert.equal(env.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER,p.link);assert.equal(env.VODKA_BUILD_ID,id);assert.equal(env.CARGO_INCREMENTAL,'0');
});
test('receipt ties reviewed commit, exact fresh paths and complete verified evidence without writing anything',()=>{
  const base='target/rebirth-clean-release-fixture';
  const compiledBytes=compiled();
  const shader=verifyCompiledShaders(tracked,retiredSource,compiledBytes);
  const value={buildId:id,...validateCheckout(args(),same()),
    tools:{target:'x86_64-pc-windows-msvc',node:'v26.5.0',git:'git version 2.56.1.windows.2',cargo:'cargo 1.98.1 (797e8a9bc fixture)',rustc:'rustc 1.98.1\ncommit-hash: 48a229ceaefd4985c50990b14116b6d856af0985\nhost: x86_64-pc-windows-msvc',msvc:'14.44.35207',windowsSdkPresent:'10.0.26100.0',...CORE_TOOL_PINS},
    locks:{'Cargo.lock':{sha256:'a'.repeat(64),lfSha256:'d7295ad28315ba81ad1404923b89ff903626321eff2eb9eb9e6d44273b8616de'}},
    snapshot:{path:base+'/snapshot',count:13,sha256:'b'.repeat(64)},
    crates:{locked:3,verified:2,nativePackages:2,absentOutsideNativeGraph:['unused@1.0.0'],archivesSha256:'c'.repeat(64)},
    binary:{path:base+'/x86_64-pc-windows-msvc/release/vodka.exe',bytes:128,sha256:'d'.repeat(64)},
    shaders:{path:base+'/shader-replace',...shader}};
  const receipt=makeCoreReceipt(value);
  assert.equal(receipt.product,'Vodka Rebirth Core');assert.equal(receipt.mode,'release');
  assert.equal(receipt.cleanNativeTarget,true);assert.deepEqual(receipt.binary,value.binary);
  for(const wrong of [{binary:{...value.binary,path:'target/release/vodka.exe'}},{snapshot:{...value.snapshot,path:base+'/other'}},
    {tools:{...value.tools,dxcSha256:'0'.repeat(64)}},{crates:{...value.crates,nativePackages:3}},
    {shaders:{...value.shaders,files:[...value.shaders.files].reverse()}},{locks:{}}]){
    assert.throws(()=>makeCoreReceipt({...value,...wrong}));
  }
});
test('public author build requires neutral local checkout and exact installed tool receipt',()=>{
  assert.equal(requireNeutralCheckoutPath('C:\\RebirthRelease\\Vodka-Rebirth','C:\\Windows'),'C:\\RebirthRelease\\Vodka-Rebirth');
  for(const bad of ['C:\\Users\\Author\\RebirthRelease\\Vodka-Rebirth','D:\\RebirthRelease\\Vodka-Rebirth','\\\\host\\share\\RebirthRelease\\Vodka-Rebirth','C:\\RebirthRelease\\Other','C:\\RebirthRelease\\Vodka-Rebirth\\..']) assert.throws(()=>requireNeutralCheckoutPath(bad,'C:\\Windows'));
  const tools={target:'x86_64-pc-windows-msvc',node:'v26.5.0',git:'git version 2.56.1.windows.2',
    cargo:'cargo 1.98.1 (797e8a9bc fixture)',rustc:'rustc 1.98.1\ncommit-hash: 48a229ceaefd4985c50990b14116b6d856af0985\nhost: x86_64-pc-windows-msvc',
    msvc:'14.44.35207',windowsSdkPresent:'10.0.26100.0',...CORE_TOOL_PINS};
  assert.doesNotThrow(()=>verifyCoreToolReceipt(tools));
  for(const bad of [{node:'v26.5.1'},{git:'git version different'},{cargo:'cargo other'},{rustc:'rustc other'},{msvc:'14.44'}, {dxcSha256:'0'.repeat(64)},{extra:'unknown'}]){
    assert.throws(()=>verifyCoreToolReceipt({...tools,...bad}));
  }
})
