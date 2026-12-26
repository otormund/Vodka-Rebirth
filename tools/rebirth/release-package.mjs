// Pure offline unsigned release-package byte writer; the preflight CLI owns filesystem provenance.
// This pure module has no filesystem input, signing, publishing or installation
// entrypoint. For reviewed unsigned output use release-offline.mjs; actual key,
// bootstrap installation and live release verification remain separate gates.
import { createHash } from 'node:crypto';
import { crc32 } from 'node:zlib';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkPE, validBuildId, verifyReleaseStamp } from './build.mjs';

// Keep the wire contract aligned with launcher/src-tauri/src/updater/signed.rs.
// The complete source-derived shader inventory is stricter than the updater's
// generic allowlist, and matches the launcher's own installed-receipt check.
const PRODUCT = 'app.otormund.vodkarebirth';
const REPOSITORY = 'otormund/Vodka-Rebirth';
const TARGET = 'x86_64-pc-windows-msvc';
const ZIP_NAME = 'vodka-rebirth-win64.zip';
const LAUNCHER = 'vodka-rebirth-launcher.exe';
const REQUIRED = [
  'vodka.exe', LAUNCHER, 'LICENSE', 'README.md', 'CHANGELOG.md',
  'licenses/Archivo-OFL.txt', 'licenses/D3D12MA-LICENSE.txt', 'licenses/D3D12MA-NOTICES.txt',
  'licenses/NIS-LICENSE.txt', 'licenses/VI-Ultrawide-CREDITS.txt',
];
const MAX_FILES = 4096;
const MAX_MEMBER = 128 * 1024 * 1024;
const MAX_ZIP = 256 * 1024 * 1024;
const MAX_MANIFEST = 512 * 1024;
const MAX_SHADER = 16 * 1024 * 1024; // pcsetup.rs bundled_fingerprint limit
const SHADER_PREFIX = 'shader-replace/';
const SOURCE_PREFIX = 'shaders/replace/';
const SHADOW = '191ecaed66eea3b1.compute.dxil';
const SHADOW_OD = 'nvidia-od/' + SHADOW;
const STEM = /^[0-9a-f]{16}\.(compute|pixel|vertex|mesh)$/;
const SOURCE = /^([0-9a-f]{16}\.(compute|pixel|vertex|mesh))\.(hlsl|views|interface|cbvs|srvs|tsrvs|tuavs)$/;
const fail = (ok,message) => { if (!ok) throw Error(message); };
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const order = (a,b) => a < b ? -1 : a > b ? 1 : 0;
const matches = (value,regex) => typeof value === 'string' && value.match(regex)?.[0] === value;

function retiredShaders(source) {
  fail(typeof source === 'string','Missing RETIRED shader source');
  // Same simple declaration as build-release.ps1, with syntax changes
  // rejected rather than silently dropping a retirement.
  const clean = source.replace(/\/\/[^\r\n]*/g,'');
  const blocks = [...clean.matchAll(/^\s*const RETIRED:\s*&\[&str\]\s*=\s*&\[(.*?)\];/gms)];
  fail(blocks.length === 1,'Expected exactly one RETIRED shader list');
  const content = blocks[0][1].trim().replace(/,$/,'').trim();
  const stems = content ? content.split(',').map(item => {
    const m = item.trim().match(/^"([^"]+)"$/);
    fail(m && matches(m[1],STEM),'Invalid RETIRED shader entry');
    return m[1];
  }) : [];
  fail(new Set(stems).size === stems.length,'Duplicate RETIRED shader entry');
  return new Set(stems);
}

/**
 * Derive the exact replacement pack from a tracked-source path inventory, not
 * an output/staging-directory scan. The caller supplies checkout provenance
 * in a future release workflow; this function itself reads no files.
 */
export function expectedShaderInventory(trackedShaderPaths,retiredSource) {
  fail(Array.isArray(trackedShaderPaths) && trackedShaderPaths.length <= MAX_FILES,'Invalid tracked shader source inventory');
  const retired = retiredShaders(retiredSource);
  const paths = new Set(), output = new Set();
  for (const path of trackedShaderPaths) {
    fail(typeof path === 'string' && path.startsWith(SOURCE_PREFIX) && !paths.has(path),'Duplicate or invalid tracked shader source');
    paths.add(path);
    const name = path.slice(SOURCE_PREFIX.length);
    // Includes/docs aren't shipped. Unknown shapes (including emitted DXIL,
    // links expressed as alternate path aliases, and extra nested members)
    // require review rather than being silently accepted.
    if (name === '.gitattributes' || name === 'README.md' || matches(name,/^[a-z0-9_]+\.(hlsli|h)$/)) continue;
    const match = name.match(SOURCE);
    fail(match && match[0] === name,'Unexpected tracked shader source: ' + name);
    const stem = match[1], ext = match[3];
    if (retired.has(stem)) continue;
    const member = stem+'.'+(ext === 'hlsl'?'dxil':ext);
    fail(!output.has(member),'Duplicate compiled shader member');
    output.add(member);
  }
  fail(output.has(SHADOW),'Missing optimized NVIDIA shadow shader source');
  for (const name of output) {
    if (!name.endsWith('.dxil')) fail(output.has(name.slice(0,name.lastIndexOf('.'))+'.dxil'),'Orphaned shader declaration: '+name);
  }
  output.add(SHADOW_OD);
  return [...output].map(name=>SHADER_PREFIX+name).sort(order);
}

export function releaseVersion(tag) {
  fail(matches(tag,/^v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$/),'Expected canonical stable Rebirth release tag');
  const version = tag.slice(1).split('.').map(Number);
  fail(version.every(n=>Number.isInteger(n)&&n>=0&&n<=65535) && version.some(n=>n>0),'Unsupported Rebirth release version');
  return version;
}
export function verifyReleaseExecutable(bytes,buildId) {
  fail(validBuildId(buildId),'Invalid paired Rebirth build ID');
  checkPE(bytes);
  const offset = bytes.readUInt32LE(0x3c);
  // Match signed.rs pe_x64, in addition to shared build.mjs PE check.
  fail(offset+26<=bytes.length && bytes.readUInt16LE(offset+6)!==0 &&
    bytes.readUInt16LE(offset+20)>=2 &&
    offset+24+bytes.readUInt16LE(offset+20)<=bytes.length &&
    bytes.readUInt16LE(offset+24)===0x20b,'Expected complete x64 PE32+ executable');
  fail(bytes.includes(Buffer.from(PRODUCT)) || bytes.includes(Buffer.from(PRODUCT,'utf16le')),'Executable missing Rebirth product identity');
  fail(!/VODKA-REBIRTH-LOCAL-QA:qa-[0-9a-f]{12}-[0-9]{14};/.test(bytes.toString('latin1')),'Local QA executable is not a public release artifact');
  verifyReleaseStamp(bytes,buildId);
}
function verifyPair(files,tag,buildId) {
  const core = files.get('vodka.exe'), launcher = files.get(LAUNCHER);
  const [a,b,c] = releaseVersion(tag);
  verifyReleaseExecutable(core,buildId);
  verifyReleaseExecutable(launcher,buildId);
  const resource = Buffer.alloc(24);
  const ms = a*65536+b, ls = c*65536;
  [0xfeef04bd,0x10000,ms,ls,ms,ls].forEach((n,i)=>resource.writeUInt32LE(n,4*i));
  fail(launcher.includes(Buffer.concat([Buffer.from('VS_VERSION_INFO\0\0','utf16le'),resource])),'Launcher version resource does not match release tag');
}

function packageInventory({files,trackedShaderPaths,retiredSource,shaderPackSha256}) {
  const shaders = expectedShaderInventory(trackedShaderPaths,retiredSource);
  const expected = new Set([...REQUIRED,...shaders]);
  fail(Array.isArray(files) && files.length <= MAX_FILES && expected.size <= MAX_FILES,'Invalid release inventory size');
  const byPath = new Map();
  let size = 0;
  for (const entry of files) {
    fail(Array.isArray(entry) && entry.length === 2,'Invalid release inventory entry');
    const [path,bytes] = entry;
    fail(expected.has(path) && !byPath.has(path),'Unlisted or duplicate release member: '+path);
    const limit = path.startsWith(SHADER_PREFIX) ? MAX_SHADER : MAX_MEMBER;
    fail(Buffer.isBuffer(bytes) && bytes.length>0 && bytes.length<=limit,'Invalid release member size: '+path);
    size += bytes.length;
    fail(size<=MAX_ZIP,'Expanded release size exceeds limit');
    byPath.set(path,bytes);
  }
  fail(byPath.size===expected.size,'Release inventory missing required member');
  // Compare the independently reviewed fresh pack aggregate (not a
  // historical source constant) against the exact buffers being packaged.
  const pin = createHash('sha256');
  for (const path of shaders) {
    pin.update(path.slice(SHADER_PREFIX.length)).update(Buffer.from([0]))
      .update(createHash('sha256').update(byPath.get(path)).digest());
  }
  fail(matches(shaderPackSha256,/^[0-9a-f]{64}$/) && pin.digest('hex')===shaderPackSha256,
    'Compiled shader fingerprint does not match reviewed receipt SHA-256');
  fail(!byPath.get(SHADER_PREFIX+SHADOW).equals(byPath.get(SHADER_PREFIX+SHADOW_OD)),
    'NVIDIA shadow variant must not be identical to optimized shader');
  return byPath;
}

// Stored ZIP, one deterministic, regular file per entry. No prefix, timestamp
// variation, directories, data descriptors, optional extra fields, ZIP64,
// split disks, entry/archive comments or bytes following the EOCD.
function zipBytes(entries) {
  let archiveSize = 22;
  for (const [name,bytes] of entries) {
    archiveSize += 30+46+2*Buffer.byteLength(name,'utf8')+bytes.length;
  }
  fail(archiveSize<=MAX_ZIP,'ZIP size exceeds signed archive limit');
  const zip = Buffer.alloc(archiveSize);
  let local = 0;
  const centralRows = [];
  for (const [path,bytes] of entries) {
    const name = Buffer.from(path,'utf8'), size = bytes.length, crc = crc32(bytes);
    fail(name.length>0 && name.length<=512,'Invalid ZIP member name');
    const row = Buffer.alloc(46);
    row.writeUInt32LE(0x02014b50,0);
    row.writeUInt16LE(0x0314,4); // UNIX / version 2.0
    row.writeUInt16LE(20,6); row.writeUInt16LE(0x800,8); row.writeUInt16LE(0x21,14);
    row.writeUInt32LE(crc,16); row.writeUInt32LE(size,20); row.writeUInt32LE(size,24);
    row.writeUInt16LE(name.length,28); row.writeUInt32LE((0o100644<<16)>>>0,38); row.writeUInt32LE(local,42);
    centralRows.push(row,name);
    zip.writeUInt32LE(0x04034b50,local);
    zip.writeUInt16LE(20,local+4); zip.writeUInt16LE(0x800,local+6); zip.writeUInt16LE(0x21,local+12);
    zip.writeUInt32LE(crc,local+14); zip.writeUInt32LE(size,local+18); zip.writeUInt32LE(size,local+22);
    zip.writeUInt16LE(name.length,local+26);
    name.copy(zip,local+30); bytes.copy(zip,local+30+name.length);
    local+=30+name.length+size;
  }
  const central = local;
  for (const row of centralRows) { row.copy(zip,local); local+=row.length; }
  zip.writeUInt32LE(0x06054b50,local);
  zip.writeUInt16LE(entries.length,local+8); zip.writeUInt16LE(entries.length,local+10);
  zip.writeUInt32LE(local-central,local+12); zip.writeUInt32LE(central,local+16);
  fail(local+22===zip.length,'Internal ZIP directory size mismatch');
  return zip;
}

/** Pure byte builder; returns unsigned bytes, never signs or writes them. */
export function makeUnsignedPackageBytes(input) {
  fail(input && typeof input==='object','Missing unsigned package fixture');
  const files = packageInventory(input);
  verifyPair(files,input.tag,input.buildId);
  const entries = [...files].sort(([a],[b])=>order(a,b));
  const zip = zipBytes(entries);
  const fileDigest = (path,bytes) => ({path,size:bytes.length,sha256:sha(bytes)});
  // Hash the bytes actually copied into the ZIP. All input is in-memory and
  // synchronous; use the archived snapshot for the digest, not external paths.
  let local = 0;
  const inventory = entries.map(([path,bytes])=>{
    const data = local+30+Buffer.byteLength(path,'utf8');
    local=data+bytes.length;
    return fileDigest(path,zip.subarray(data,local));
  });
  const manifest = Buffer.from(JSON.stringify({
    schema:1,product:PRODUCT,repository:REPOSITORY,target:TARGET,
    tag:input.tag,build_id:input.buildId,archive:fileDigest(ZIP_NAME,zip),files:inventory,
  },null,2)+'\n','utf8');
  fail(manifest.length<=MAX_MANIFEST,'Raw manifest size exceeds signed limit');
  return {zip,manifest};
}

// Test compatibility: existing synthetic writer fixtures use the original name.
export const makeUnsignedFixturePackage=makeUnsignedPackageBytes;

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
  console.error('Live release packaging disabled for this pure byte writer. Use the reviewed unsigned preflight in release-offline.mjs; real signing and live receipt/bootstrap verification are separate release gates.');
  process.exitCode=1;
}
