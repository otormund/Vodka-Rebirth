import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { expectedShaderInventory, makeUnsignedFixturePackage } from './release-package.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const sha = b => createHash('sha256').update(b).digest('hex');
const tag = 'v0.0.1', buildId = '123456789abc-20261225180000';
const product = 'app.otormund.vodkarebirth';
const launcher = 'vodka-rebirth-launcher.exe';
const shadow = 'shader-replace/191ecaed66eea3b1.compute.dxil';
const variant = 'shader-replace/nvidia-od/191ecaed66eea3b1.compute.dxil';
const other = 'shader-replace/0123456789abcdef.pixel.dxil';
const required = [
  'vodka.exe', launcher, 'LICENSE', 'README.md', 'CHANGELOG.md',
  'licenses/Archivo-OFL.txt', 'licenses/D3D12MA-LICENSE.txt', 'licenses/D3D12MA-NOTICES.txt',
  'licenses/NIS-LICENSE.txt', 'licenses/VI-Ultrawide-CREDITS.txt',
];
const tracked = [
  'shaders/replace/.gitattributes', 'shaders/replace/README.md', 'shaders/replace/include.hlsli',
  other.replace('shader-replace/', 'shaders/replace/').replace('.dxil', '.hlsl'),
  other.replace('shader-replace/', 'shaders/replace/').replace('.dxil', '.views'),
  shadow.replace('shader-replace/', 'shaders/replace/').replace('.dxil', '.hlsl'),
  'shaders/replace/aaaaaaaaaaaaaaaa.compute.hlsl',
  'shaders/replace/aaaaaaaaaaaaaaaa.compute.views',
];
const retired = '// Retired.\nconst RETIRED: &[&str] = &[\n "aaaaaaaaaaaaaaaa.compute", // note\n];';
const shaderPaths = [other, other.replace('.dxil','.views'), shadow, variant].sort();
function fixturePe(isLauncher, tagOverride = tag, stamp = buildId) {
  const data = Buffer.alloc(0x80 + 24 + 0xf0);
  data.write('MZ'); data.writeUInt32LE(0x80,0x3c); data.write('PE\0\0',0x80);
  data.writeUInt16LE(0x8664,0x84); data.writeUInt16LE(1,0x86); data.writeUInt16LE(0xf0,0x94); data.writeUInt16LE(0x20b,0x98);
  const tail = [Buffer.from('VODKA-BUILD-ID:' + stamp + ';'), Buffer.from(product)];
  if (isLauncher) {
    const [a,b,c] = tagOverride.slice(1).split('.').map(Number);
    const ms = a * 65536 + b, ls = c * 65536;
    const fixed = Buffer.alloc(24); [0xfeef04bd,0x10000,ms,ls,ms,ls].forEach((x,i)=>fixed.writeUInt32LE(x,i*4));
    tail.push(Buffer.from('VS_VERSION_INFO\0\0','utf16le'),fixed);
  }
  return Buffer.concat([data,...tail]);
}
function packPin(files) {
  const digest = createHash('sha256');
  for (const [name, bytes] of files.filter(([name])=>name.startsWith('shader-replace/')).sort(([a],[b])=>a < b ? -1 : a > b ? 1 : 0)) {
    digest.update(name.slice('shader-replace/'.length)).update(Buffer.from([0])).update(Buffer.from(sha(bytes),'hex'));
  }
  return digest.digest('hex');
}
function fixture(paths = shaderPaths, sources = tracked, retiredText = retired) {
  const files = [...required,...paths].map(name => [name, name === 'vodka.exe' ? fixturePe(false) : name === launcher ? fixturePe(true) : Buffer.from('synthetic fixture: '+name+'\n')]);
  return {tag,buildId,files,trackedShaderPaths:sources,retiredSource:retiredText,shaderPackSha256:packPin(files)};
}
function mutate(f,path,fn) {
  const files = f.files.map(([name,data]) => [name,name === path ? fn(Buffer.from(data)) : data]);
  return {...f, files};
}
function crc32(bytes) {
  // Independent small bit-at-a-time oracle, not the writer's CRC implementation.
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit=0; bit<8; bit++) crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
  }
  return (crc ^ 0xffffffff) >>> 0;
}
function inspectArchive(zip, expected) {
  const u16 = i => zip.readUInt16LE(i), u32 = i => zip.readUInt32LE(i);
  const end = zip.length-22;
  assert.equal(u32(end),0x06054b50);
  assert.equal(u32(end+4),0); assert.equal(u16(end+8),expected.size); assert.equal(u16(end+10),expected.size); assert.equal(u16(end+20),0);
  const central = u32(end+16);
  assert.equal(central+u32(end+12),end);
  let row = central, local = 0;
  const found = [];
  while (row < end) {
    assert.equal(u32(row),0x02014b50); assert.equal(u32(local),0x04034b50);
    assert.equal(u32(row+42),local);
    assert.equal(u16(row+8),0x800); assert.equal(u16(local+6),0x800);
    assert.equal(u16(row+10),0); assert.equal(u16(local+8),0);
    assert.equal(u16(row+12),0); assert.equal(u16(local+10),0); assert.equal(u16(row+14),0x21); assert.equal(u16(local+12),0x21);
    const length = u16(row+28);
    assert.equal(u16(local+26),length);
    for (const at of [row+30,row+32,row+34,local+28]) assert.equal(u16(at),0);
    const name = zip.subarray(row+46,row+46+length).toString('utf8');
    assert.equal(zip.subarray(local+30,local+30+length).toString('utf8'),name);
    assert.ok(!name.endsWith('/')); assert.equal((u32(row+38)>>>16)&0xf000,0x8000);
    const bytes = expected.get(name);
    assert.ok(bytes, name); assert.ok(!found.includes(name),name);
    found.push(name);
    assert.equal(u32(row+16),crc32(bytes)); assert.equal(u32(local+14),crc32(bytes));
    for (const at of [row+20,row+24,local+18,local+22]) assert.equal(u32(at),bytes.length);
    const data = local+30+length;
    assert.deepEqual(zip.subarray(data,data+bytes.length),bytes);
    local = data+bytes.length; row += 46+length;
  }
  assert.equal(row,end); assert.equal(local,central);
  assert.deepEqual(found,[...expected.keys()].sort());
}

test('tracked replacement sources map to exact shader pack including the separate Blackwell variant', () => {
  assert.deepEqual(expectedShaderInventory(tracked,retired),shaderPaths);
  for (const bad of [
    [...tracked,tracked[3]],
    [...tracked,'shaders/replace/ffffffffffffffff.compute.views'],
    [...tracked,'shaders/replace/FFFFFFFFFFFFFFFF.pixel.hlsl'],
    [...tracked,'shaders/replace/outside/0123456789abcdef.pixel.hlsl'],
    [...tracked,'shaders/replace/0123456789abcdef.pixel.dxil'],
    tracked.filter(p=>!p.includes('191ecaed66eea3b1')),
  ]) assert.throws(()=>expectedShaderInventory(bad,retired),/shader|source|retired/i);
  assert.throws(()=>expectedShaderInventory(tracked,'const RETIRED: &[&str] = &["not-a-shader"];'),/retired/i);
});
test('the repository inventory agrees with the currently shipped names, not generated build/cache contents', () => {
  const listed = execFileSync('git',['ls-files','-z','--','shaders/replace'],{cwd:root,encoding:'utf8'}).split('\0').filter(Boolean);
  const retiredSource = readFileSync(new URL('../../crates/larp-gpu/src/retired_shaders.rs',import.meta.url),'utf8');
  const names = expectedShaderInventory(listed,retiredSource);
  assert.equal(listed.length,206);
  assert.equal(names.length,184);
  assert.ok(names.includes(shadow) && names.includes(variant));
  assert.ok(!names.some(n=>n.includes('adc5c689b0552cc2')));
  const f = fixture(names, listed, retiredSource);
  const {zip,manifest} = makeUnsignedFixturePackage(f);
  assert.equal(JSON.parse(manifest).files.length,194);
  inspectArchive(zip,new Map(f.files));
});
test('canonical unsigned fixture ZIP and raw manifest are deterministic and exact', () => {
  const f = fixture();
  const first = makeUnsignedFixturePackage(f);
  const second = makeUnsignedFixturePackage({...f,files:[...f.files].reverse(),trackedShaderPaths:[...tracked].reverse()});
  assert.ok(Buffer.isBuffer(first.zip) && Buffer.isBuffer(first.manifest));
  assert.deepEqual(first,second);
  assert.deepEqual(Object.keys(first).sort(),['manifest','zip']);
  const data = JSON.parse(first.manifest);
  const files = [...f.files].sort(([a],[b])=>a<b?-1:a>b?1:0).map(([path,b])=>({path,size:b.length,sha256:sha(b)}));
  assert.deepEqual(data,{
    schema:1, product,repository:'otormund/Vodka-Rebirth',target:'x86_64-pc-windows-msvc',
    tag, build_id:buildId, archive:{path:'vodka-rebirth-win64.zip',size:first.zip.length,sha256:sha(first.zip)},files,
  });
  assert.equal(first.manifest.toString('utf8'),JSON.stringify(data,null,2)+'\n');
  inspectArchive(first.zip,new Map(f.files));
});
test('member policy is exact: no extra, missing, duplicate, alias, directory or runtime/user-data paths', () => {
  const f = fixture();
  for (const path of [...required,...shaderPaths]) assert.throws(()=>makeUnsignedFixturePackage({...f,files:f.files.filter(([p])=>p!==path)}),/inventory|missing/i,path);
  for (const path of ['runtime.dll','dlss/nvngx_dlss.dll','D3D12/D3D12Core.dll','save.dat','config.toml',
    'shader-replace/aaaaaaaaaaaaaaaa.compute.dxil','shader-replace/aaaaaaaaaaaaaaaa.compute.views','shader-replace/nvidia-od/',
    'shader-replace/nvidia-od/0123456789abcdef.pixel.dxil','../README.md','licenses\\NIS-LICENSE.txt','README.md:evil','readme.md','README.md','rebirth-update.sig','update-helper.exe']) {
    assert.throws(()=>makeUnsignedFixturePackage({...f,files:[...f.files,[path,Buffer.from('fixture')]]}),/inventory|member|duplicate/i,path);
  }
});
test('member bytes obey release and shader-specific limits and pinned shader fingerprint', () => {
  const f = fixture();
  for (const size of [0,16*1024*1024+1]) assert.throws(()=>makeUnsignedFixturePackage(mutate(f,shadow,()=>Buffer.alloc(size))),/size/i);
  assert.throws(()=>makeUnsignedFixturePackage(mutate(f,'README.md',()=>Buffer.alloc(128*1024*1024+1))),/size/i);
  const giant = Buffer.alloc(128*1024*1024);
  assert.throws(()=>makeUnsignedFixturePackage({...f,files:f.files.map(([p,b])=>[p, ['LICENSE','README.md','CHANGELOG.md'].includes(p)?giant:b])}),/size|limit/i);
  assert.throws(()=>makeUnsignedFixturePackage({...f,shaderPackSha256:'0'.repeat(64)}),/fingerprint|sha/i);
  assert.throws(()=>makeUnsignedFixturePackage(mutate(f,other,b=>Buffer.concat([b,Buffer.from('tampered')]))),/fingerprint/i);
  const same = mutate(f,variant,()=>f.files.find(([p])=>p===shadow)[1]);
  assert.throws(()=>makeUnsignedFixturePackage({...same,shaderPackSha256:packPin(same.files)}),/variant|identical/i);
});
test('fixture executable pair requires strict x64 PE, same build ID, product, and launcher version resource', () => {
  const f = fixture();
  for (const which of ['vodka.exe',launcher]) {
    for (const alter of [
      b=>{b.writeUInt16LE(0x14c,0x84);return b}, b=>{b.writeUInt16LE(0,0x86);return b},
      b=>{b.writeUInt16LE(0,0x94);return b}, b=>{b.writeUInt16LE(0x10b,0x98);return b},
      b=>{b.fill(0,b.indexOf(product),b.indexOf(product)+product.length);return b},
      ()=>fixturePe(which===launcher,tag,'ffffffffffff-20261225180000'),
      b=>Buffer.concat([b,Buffer.from('VODKA-BUILD-ID:ffffffffffff-20261225180000;')]),
    ]) assert.throws(()=>makeUnsignedFixturePackage(mutate(f,which,alter)),/PE|x64|product|stamp|build/i,which);
  }
  assert.throws(()=>makeUnsignedFixturePackage(mutate(f,launcher,()=>fixturePe(true,'v0.0.2'))),/version/i);
  for (const invalid of ['v0.0.0','v0.0.01','v0.0.1\n','v0.0.1-rc.1','v65536.0.1']) assert.throws(()=>makeUnsignedFixturePackage({...f,tag:invalid}),/version|tag/i);
  for (const invalid of ['dev','123456789abc-20261325180000','123456789abc-20261225180000\n']) assert.throws(()=>makeUnsignedFixturePackage({...f,buildId:invalid}),/build/i);
});
test('public package rejects a local QA executable even when carrying a valid release stamp', () => {
  const f = fixture();
  for (const which of ['vodka.exe',launcher]) {
    const marked = mutate(f,which,b=>Buffer.concat([b,Buffer.from('VODKA-REBIRTH-LOCAL-QA:qa-123456789abc-20261225180000;')]));
    assert.throws(()=>makeUnsignedFixturePackage(marked),/local QA/i,which);
  }
  // Validation code may contain the marker prefix, but not a full QA identity.
  const checker = mutate(f,launcher,b=>Buffer.concat([b,Buffer.from('VODKA-REBIRTH-LOCAL-QA:')]));
  assert.doesNotThrow(()=>makeUnsignedFixturePackage(checker));
});
test('command-line live packaging is deliberately refused without any installed build or signing key', () => {
  const file = fileURLToPath(new URL('./release-package.mjs',import.meta.url));
  for (const args of [[],['release'],['release','--fixture'],['--input','nonexistent','--output','nonexistent']]) {
    const res=spawnSync(process.execPath,[file,...args],{encoding:'utf8',cwd:root});
    assert.notEqual(res.status,0);
    assert.match(res.stderr,/live release packaging disabled|unavailable/i);
    assert.match(res.stderr,/receipt.*bootstrap|bootstrap.*receipt/i);
  }
});

test('checked-in cross-language fixture preserves the exact unsigned Node ZIP and manifest bytes', () => {
  const [label, raw, archive, end] = readFileSync(new URL('./release-package.fixture.hex',import.meta.url),'utf8').split(/\r?\n/);
  assert.equal(label,'unsigned synthetic Node package fixture v1');
  assert.equal(end,'');
  assert.match(raw,/^manifest=[0-9a-f]+$/);
  assert.match(archive,/^zip=[0-9a-f]+$/);
  const result = makeUnsignedFixturePackage(fixture());
  assert.equal(raw,'manifest='+result.manifest.toString('hex'));
  assert.equal(archive,'zip='+result.zip.toString('hex'));
});

import { generateKeyPairSync, verify as verifySignature } from 'node:crypto';
import { makeUnsignedHelperDescriptor, makeSignedFixtureRelease } from './release-signing.mjs';

const helperName = 'vodka-rebirth-bootstrap.exe';
const helperMarker = 'VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:1;';
const helperEntry = 'VODKA-REBIRTH-BOOTSTRAP-ENTRY:1;';
function fixtureHelper() { return Buffer.concat([fixturePe(false),Buffer.from(helperMarker),Buffer.from(helperEntry)]); }
function fixtureKey() {
  // In-memory test key only; never persist or print the private key.
  const {publicKey, privateKey} = generateKeyPairSync('ed25519');
  const publicPin = publicKey.export({type:'spki',format:'der'}).subarray(-32).toString('hex');
  return {publicKey,privateKey,publicPin};
}
test('bootstrap helper has an independently authenticated purpose/protocol-specific descriptor', () => {
  const helperBytes=fixtureHelper();
  const raw = makeUnsignedHelperDescriptor({tag,buildId,helperBytes});
  const parsed=JSON.parse(raw);
  assert.deepEqual(parsed,{
    schema:1,kind:'rebirth-bootstrap-helper',product,repository:'otormund/Vodka-Rebirth',
    target:'x86_64-pc-windows-msvc',tag,build_id:buildId,protocol:1,
    helper:{path:helperName,size:helperBytes.length,sha256:sha(helperBytes)},
  });
  assert.equal(raw.toString('utf8'),JSON.stringify(parsed,null,2)+'\n');
  for(const bytes of [
    fixturePe(false),
    Buffer.concat([fixturePe(false),Buffer.from(helperMarker)]),
    Buffer.concat([fixturePe(false),Buffer.from(helperEntry)]),
    Buffer.concat([helperBytes,Buffer.from('VODKA-REBIRTH-BOOTSTRAP-ENTRY:2;')]),
    Buffer.concat([helperBytes,Buffer.from('VODKA-REBIRTH-BOOTSTRAP-ENTRY:01;')]),
    Buffer.concat([helperBytes,Buffer.from('VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:2;')]),
    Buffer.concat([helperBytes,Buffer.from('VODKA-BUILD-ID:ffffffffffff-20261225180000;')]),
    Buffer.from(helperBytes).fill(0,0x84,0x86),
    Buffer.from(helperBytes).fill(0,0x98,0x9a),
    Buffer.from(helperBytes).fill(0,helperBytes.indexOf(product),helperBytes.indexOf(product)+product.length),
  ]) assert.throws(()=>makeUnsignedHelperDescriptor({tag,buildId,helperBytes:bytes}),/helper|PE|product|protocol|entry|stamp|build/i);
  assert.throws(()=>makeUnsignedHelperDescriptor({tag,buildId,helperBytes:Buffer.alloc(64*1024*1024+1)}),/size/i);
  assert.throws(()=>makeUnsignedHelperDescriptor({tag:'v0.0.00',buildId,helperBytes}),/tag|version/i);
  assert.throws(()=>makeUnsignedHelperDescriptor({tag,buildId:'dev',helperBytes}),/build/i);
});
test('fixture-only signer derives the public pin from an Ed25519 key and signs exactly both raw envelopes', () => {
  const key=fixtureKey(), packageInput=fixture(), helperBytes=fixtureHelper();
  const input={packageInput,helperBytes,privateKey:key.privateKey,publicPin:key.publicPin};
  const assets=makeSignedFixtureRelease(input);
  assert.deepEqual(Object.keys(assets).sort(),[
    'vodka-rebirth-win64.zip','rebirth-update.json','rebirth-update.sig',
    helperName,'rebirth-bootstrap.json','rebirth-bootstrap.sig',
  ].sort());
  assert.deepEqual(assets[helperName],helperBytes);
  assert.deepEqual(assets['rebirth-update.json'],makeUnsignedFixturePackage(packageInput).manifest);
  assert.deepEqual(assets['rebirth-bootstrap.json'],makeUnsignedHelperDescriptor({tag,buildId,helperBytes}));
  for(const prefix of ['rebirth-update','rebirth-bootstrap']) {
    const raw=assets[prefix+'.json'], signature=assets[prefix+'.sig'];
    assert.equal(signature.length,64);
    assert.ok(verifySignature(null,raw,key.publicKey,signature));
    assert.ok(!verifySignature(null,Buffer.concat([raw,Buffer.from(' ')]),key.publicKey,signature));
    assert.ok(!verifySignature(null,raw,fixtureKey().publicKey,signature));
  }
  assert.equal(JSON.parse(assets['rebirth-update.json']).archive.sha256,sha(assets['vodka-rebirth-win64.zip']));
  for(const publicPin of ['', '0'.repeat(64),key.publicPin.toUpperCase(),fixtureKey().publicPin,key.publicPin+'\n\n']) {
    assert.throws(()=>makeSignedFixtureRelease({...input,publicPin}),/pin|key/i);
  }
  const wrongKey=generateKeyPairSync('ec',{namedCurve:'prime256v1'}).privateKey;
  assert.throws(()=>makeSignedFixtureRelease({...input,privateKey:wrongKey}),/Ed25519/i);
  assert.throws(()=>makeSignedFixtureRelease({...input,helperBytes:fixturePe(false)}),/protocol/i);
  assert.throws(()=>makeSignedFixtureRelease({...input,packageInput:mutate(packageInput,other,b=>Buffer.concat([b,Buffer.from('tamper')]))}),/fingerprint/i);
  assert.deepEqual(makeSignedFixtureRelease(input),assets);
});
test('release signing CLI refuses incomplete, key generation or noninteractive credential arguments', () => {
  const file=fileURLToPath(new URL('./release-signing.mjs',import.meta.url));
  for(const args of [[],['sign'],['generate-key'],['sign','--key','nonexistent'],['sign','--passphrase','fixture']]) {
    const result=spawnSync(process.execPath,[file,...args],{cwd:root,encoding:'utf8'});
    assert.notEqual(result.status,0);
    assert.match(result.stderr,/release signing refused/i);
    assert.match(result.stderr,/reviewed|version|argument|interactive/i);
    assert.ok(!result.stdout.includes('Signed candidate only'));
  }
});

test('bootstrap envelope cross-language fixture is exact Node-produced bytes, not release code or a real key', () => {
  const [label,manifest,helper,end] = readFileSync(new URL('./release-helper.fixture.hex',import.meta.url),'utf8').split(/\r?\n/);
  assert.equal(label,'unsigned synthetic Node bootstrap helper v1');
  assert.equal(end,'');
  const helperBytes=fixtureHelper();
  assert.equal(helper,'helper='+helperBytes.toString('hex'));
  assert.equal(manifest,'manifest='+makeUnsignedHelperDescriptor({tag,buildId,helperBytes}).toString('hex'));
});
