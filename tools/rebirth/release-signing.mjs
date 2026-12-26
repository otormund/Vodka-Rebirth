// Offline signing of exact, independently reviewed Rebirth release candidates.
// No key generation, network, arbitrary byte signatures or publication.
import { createHash, createPrivateKey, createPublicKey, KeyObject, sign, verify } from 'node:crypto';
import { isAbsolute, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { makeUnsignedFixturePackage, releaseVersion, verifyReleaseExecutable } from './release-package.mjs';
import { validBuildId, requireNeutralCheckoutPath } from './build.mjs';
import { prepareSigningCandidate, readCandidateSigningKey, writeSignedCandidate } from './release-offline.mjs';

const PRODUCT = 'app.otormund.vodkarebirth';
const REPOSITORY = 'otormund/Vodka-Rebirth';
const TARGET = 'x86_64-pc-windows-msvc';
const KIND = 'rebirth-bootstrap-helper';
const HELPER = 'vodka-rebirth-bootstrap.exe';
const HELPER_MANIFEST_LIMIT = 16 * 1024;
const HELPER_LIMIT = 64 * 1024 * 1024;
const SPKI_PREFIX = Buffer.from('302a300506032b6570032100','hex'); // Ed25519 RFC 8410
const fail = (ok,message) => { if (!ok) throw Error(message); };
const sha = bytes => createHash('sha256').update(bytes).digest('hex');

/** Separate purpose-bound helper envelope; pair manifest schema 1 is unchanged. */
export function makeUnsignedHelperDescriptor({tag,buildId,helperBytes}) {
  releaseVersion(tag);
  fail(Buffer.isBuffer(helperBytes) && helperBytes.length>0 && helperBytes.length<=HELPER_LIMIT,'Invalid bootstrap helper size');
  verifyReleaseExecutable(helperBytes,buildId);
  const markers = [...helperBytes.toString('latin1').matchAll(/VODKA-REBIRTH-BOOTSTRAP-PROTOCOL:([0-9]+);/g)].map(m=>m[1]);
  fail(markers.length>0 && markers.every(n=>n==='1'),'Bootstrap helper protocol marker is missing or conflicting');
  const entryMarkers = [...helperBytes.toString('latin1').matchAll(/VODKA-REBIRTH-BOOTSTRAP-ENTRY:([0-9]+);/g)].map(m=>m[1]);
  fail(entryMarkers.length>0 && entryMarkers.every(n=>n==='1'),'Bootstrap helper entry marker is missing or conflicting');
  const raw = Buffer.from(JSON.stringify({
    schema:1,kind:KIND,product:PRODUCT,repository:REPOSITORY,target:TARGET,tag,build_id:buildId,protocol:1,
    helper:{path:HELPER,size:helperBytes.length,sha256:sha(helperBytes)},
  },null,2)+'\n','utf8');
  fail(raw.length<=HELPER_MANIFEST_LIMIT,'Bootstrap helper descriptor exceeds size limit');
  return raw;
}

function matchingPublicKey(privateKey,pin) {
  fail(privateKey instanceof KeyObject && privateKey.type==='private' && privateKey.asymmetricKeyType==='ed25519',
    'Expected an Ed25519 private KeyObject');
  fail(typeof pin==='string','Missing committed signing public key pin');
  const rawPin=pin.replace(/\r?\n$/,'');
  fail(rawPin.length===64 && /^[0-9a-f]{64}$/.test(rawPin) && !/^0{64}$/.test(rawPin),
    'Invalid committed signing public key pin');
  const publicKey=createPublicKey(privateKey);
  const encoded=publicKey.export({type:'spki',format:'der'});
  // The launcher pins the original 32 raw public-key bytes, not arbitrary
  // ASN.1 trailing data or a key independently supplied by the signer.
  fail(encoded.length===SPKI_PREFIX.length+32 && encoded.subarray(0,SPKI_PREFIX.length).equals(SPKI_PREFIX)
    && encoded.subarray(SPKI_PREFIX.length).toString('hex')===rawPin,'Private key does not match the committed Rebirth signing pin');
  return publicKey;
}
function detached(raw,privateKey,publicKey) {
  const signature=sign(null,raw,privateKey);
  fail(signature.length===64 && verify(null,raw,publicKey,signature),'Detached Ed25519 signature verification failed');
  return signature;
}

/**
 * Fixture-only byte path. The caller supplies an in-memory KeyObject (tests
 * use ephemeral keys); this fixture helper never generates, loads or writes keys.
 * It signs only manifests constructed by the exact package and helper
 * writers, never arbitrary caller-supplied raw JSON or executable paths.
 */
export function makeSignedFixtureRelease({packageInput,helperBytes,privateKey,publicPin}) {
  const publicKey=matchingPublicKey(privateKey,publicPin);
  const {zip,manifest}=makeUnsignedFixturePackage(packageInput);
  fail(Buffer.isBuffer(helperBytes) && helperBytes.length>0 && helperBytes.length<=HELPER_LIMIT,'Invalid bootstrap helper size');
  const helper=Buffer.from(helperBytes);
  const helperManifest=makeUnsignedHelperDescriptor({tag:packageInput.tag,buildId:packageInput.buildId,helperBytes:helper});
  return {
    'vodka-rebirth-win64.zip':zip,
    'rebirth-update.json':manifest,
    'rebirth-update.sig':detached(manifest,privateKey,publicKey),
    [HELPER]:helper,
    'rebirth-bootstrap.json':helperManifest,
    'rebirth-bootstrap.sig':detached(helperManifest,privateKey,publicKey),
  };
}

/** No path to a private key or passphrase may be supplied on the command
 * line. The only admitted invocation describes the independently reviewed
 * candidate and where to put a new signed asset directory. */
export function parseSigningArgs(argv) {
  const [mode,...args]=argv;
  fail(mode==='sign','Use sign with an independently reviewed candidate and build receipt; key material is interactive only');
  const fields={'--tag':'tag','--build-id':'buildId','--stage':'stage','--review-sha256':'reviewSha256','--candidate':'candidate','--out':'out'};
  const result={};
  while(args.length){
    const option=args.shift(),field=fields[option],value=args.shift();
    fail(Object.hasOwn(fields,option)&&!(field in result)&&typeof value==='string'&&!value.startsWith('--'),
      'Unknown, duplicate or incomplete signing argument');
    result[field]=value;
  }
  fail(typeof result.tag==='string','Missing exact release tag argument');
  releaseVersion(result.tag);
  fail(validBuildId(result.buildId),'Missing or invalid reviewed build ID');
  fail(typeof result.reviewSha256==='string'&&/^[0-9a-f]{64}$/.test(result.reviewSha256),'Missing reviewed release receipt SHA-256');
  for(const field of ['stage','candidate','out'])fail(typeof result[field]==='string'&&isAbsolute(result[field]),
    'Missing absolute signing argument: '+field);
  return result;
}

// Generic OpenSSL PEM decoding accepts an unencrypted PrivateKeyInfo even
// with a forged ENCRYPTED PRIVATE KEY label. Require the actual definite,
// canonical DER EncryptedPrivateKeyInfo (algorithm identifier + ciphertext).
function derItem(bytes,start,tag) {
  fail(bytes[start]===tag&&start+2<=bytes.length,'Expected encrypted PKCS#8 DER structure');
  let pos=start+1,length=bytes[pos++];
  if(length&128){
    const n=length&127;
    fail(n>=1&&n<=3&&pos+n<=bytes.length&&bytes[pos]!==0,'Invalid encrypted PKCS#8 DER length');
    length=0;
    for(let i=0;i<n;i++)length=length*256+bytes[pos++];
    fail(length>=128,'Noncanonical encrypted PKCS#8 DER length');
  }
  const end=pos+length;
  fail(end<=bytes.length,'Truncated encrypted PKCS#8 DER');
  return {start:pos,end};
}
function requireEncryptedPKCS8(bytes){
  fail(Buffer.isBuffer(bytes)&&bytes.length>0&&bytes.length<=32*1024&&bytes.every(v=>v<128),
    'Expected an encrypted PKCS#8 PEM key');
  const lines=bytes.toString('ascii').split(/\r?\n/);
  if(lines.at(-1)==='')lines.pop();
  fail(lines.shift()==='-----BEGIN ENCRYPTED PRIVATE KEY-----'&&lines.pop()==='-----END ENCRYPTED PRIVATE KEY-----'
    &&lines.length>0&&lines.every(line=>/^[A-Za-z0-9+/=]{1,64}$/.test(line)),'Expected one encrypted PKCS#8 PEM key');
  const base64=lines.join(''),der=Buffer.from(base64,'base64');
  try {
    fail(der.length>0&&der.toString('base64')===base64,'Invalid encrypted PKCS#8 PEM encoding');
    const outer=derItem(der,0,0x30);
    fail(outer.end===der.length,'Unexpected encrypted PKCS#8 DER bytes');
    const algorithm=derItem(der,outer.start,0x30);
    // PBES2 (RFC 8018), also used by the owner key generator. Reject a
    // plaintext PrivateKeyInfo and unsupported legacy encryption algorithms.
    const oid=derItem(der,algorithm.start,0x06);
    fail(der.subarray(oid.start,oid.end).equals(Buffer.from('2a864886f70d01050d','hex')),
      'Expected PBES2 encrypted PKCS#8 key');
    const params=derItem(der,oid.end,0x30);
    fail(params.end===algorithm.end,'Invalid encrypted PKCS#8 algorithm parameters');
    const ciphertext=derItem(der,algorithm.end,0x04);
    fail(ciphertext.start<ciphertext.end&&ciphertext.end===outer.end,'Invalid encrypted PKCS#8 ciphertext');
  } finally {der.fill(0);}
}

/** The actual offline signing path. Source, stage, review, candidate, pin
 * and output are independently revalidated; there is no arbitrary-byte
 * production signing API, and no key material is returned or written. */
export function signReviewedCandidate(options,passphrase) {
  fail(Buffer.isBuffer(passphrase)&&passphrase.length>0&&passphrase.length<=4096,'Expected an interactive key passphrase');
  const prepared=prepareSigningCandidate(options);
  const encrypted=readCandidateSigningKey(prepared,options.keyFile);
  let privateKey;
  try {
    requireEncryptedPKCS8(encrypted);
    try {privateKey=createPrivateKey({key:encrypted,format:'pem',passphrase});}
    catch {throw Error('Could not decrypt the encrypted PKCS#8 key with that passphrase');}
  } finally {encrypted.fill(0);}
  const publicKey=matchingPublicKey(privateKey,prepared.publicPin);
  const signatures={
    'rebirth-update.sig':detached(prepared.manifest,privateKey,publicKey),
    'rebirth-bootstrap.sig':detached(prepared.bootstrap,privateKey,publicKey),
  };
  return writeSignedCandidate(prepared,signatures);
}

async function runSigningCli(){
  try {
    fail(process.platform==='win32'&&process.arch==='x64'&&process.versions.node==='26.5.0',
      'Requires pinned Windows x64 Node 26.5.0');
    const args=parseSigningArgs(process.argv.slice(2));
    const checkout=fileURLToPath(new URL('../../',import.meta.url));
    fail(process.stdin.isTTY&&process.stderr.isTTY,'Release signing requires an interactive local terminal');
    requireNeutralCheckoutPath(checkout,process.env.SystemRoot||process.env.SYSTEMROOT);
    // Refuse an invalid reviewed candidate before asking for any secret.
    prepareSigningCandidate({...args,checkout});
    const {readSecret}=await import('./release-key.mjs');
    // Neither the path nor the passphrase is echoed or admitted by argv/env.
    const pathBytes=await readSecret('Encrypted PKCS#8 key file (absolute path, hidden): ');
    let keyFile;
    try {keyFile=new TextDecoder('utf-8',{fatal:true}).decode(pathBytes);}
    finally {pathBytes.fill(0);}
    const passphrase=await readSecret('Key passphrase (hidden): ');
    try {
      const result=signReviewedCandidate({...args,checkout,keyFile},passphrase);
      console.log(JSON.stringify(result,null,2));
      console.log('Signed candidate only. Live signed QA, independent bootstrap fingerprint and publication approval remain required.');
    } finally {passphrase.fill(0);}
  } catch(error){
    // Filesystem errors may include the provided key's private location.
    const message=error?.code?'Could not access reviewed signing input/output':error?.message;
    console.error('RELEASE SIGNING REFUSED: '+(message||'Signing failed'));
    process.exitCode=1;
  }
}

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
  void runSigningCli();
}
