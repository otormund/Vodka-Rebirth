// Owner-only offline key preparation. No network, no private-key bytes in Git,
// no secrets accepted via command-line options, environment or logs.
import { generateKeyPairSync, timingSafeEqual } from 'node:crypto';
import { createInterface } from 'node:readline';
import { Writable } from 'node:stream';
import { closeSync, existsSync, fsyncSync, lstatSync, mkdirSync, openSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';

const fail=(ok,msg)=>{if(!ok)throw Error(msg);};
const PIN_PREFIX=Buffer.from('302a300506032b6570032100','hex');
const samePath=(a,b)=>process.platform==='win32'?resolve(a).toLowerCase()===resolve(b).toLowerCase():resolve(a)===resolve(b);
const overlaps=(a,b)=>{ const r=relative(resolve(a),resolve(b)); return samePath(a,b)||(!isAbsolute(r)&&r!=='..'&&!r.startsWith('..'+sep)); };

/** Local interactive TTY input, with all readline echo suppressed. */
export async function readSecret(prompt,{input=process.stdin,output=process.stderr}={}) {
  fail(input.isTTY===true&&output.isTTY===true&&typeof input.setRawMode==='function',
    'Use an interactive terminal; secrets cannot be read from redirected input');
  const raw=input.isRaw===true;
  const muted=new Writable({write(_chunk,_enc,callback){callback();}});
  muted.isTTY=true; muted.columns=output.columns||80;
  return new Promise((res,rej)=>{
    let rl,settled=false;
    const finish=(error,value)=>{
      if(settled)return; settled=true;
      try { rl?.close(); } catch { error??=Error('Could not close interactive terminal'); }
      try { input.setRawMode(raw); } catch { error??=Error('Could not restore interactive terminal'); }
      try { output.write('\n'); } catch { error??=Error('Could not write interactive terminal'); }
      if(error){value?.fill(0);rej(error);}else res(value);
    };
    try {
      rl=createInterface({input,output:muted,terminal:true,historySize:0});
      rl.once('SIGINT',()=>finish(Error('Interactive input cancelled')));
      rl.once('close',()=>finish(Error('Interactive input cancelled')));
      rl.once('error',()=>finish(Error('Interactive input failed')));
      output.write(prompt);
      rl.question('',answer=>finish(null,Buffer.from(answer,'utf8')));
    } catch { finish(Error('Could not open interactive terminal')); }
  });
}

/** Generate only encrypted PKCS#8 and a 32-byte Ed25519 public pin. */
export function createEncryptedKey(passphrase) {
  fail(Buffer.isBuffer(passphrase)&&passphrase.length>=16&&passphrase.length<=1024,
    'Choose a passphrase of at least 16 UTF-8 bytes and no more than 1024');
  const {publicKey,privateKey}=generateKeyPairSync('ed25519',{
    publicKeyEncoding:{type:'spki',format:'der'},
    privateKeyEncoding:{type:'pkcs8',format:'pem',cipher:'aes-256-cbc',passphrase}
  });
  fail(publicKey.length===PIN_PREFIX.length+32&&publicKey.subarray(0,PIN_PREFIX.length).equals(PIN_PREFIX),
    'Unexpected Ed25519 public-key encoding');
  const publicPin=publicKey.subarray(PIN_PREFIX.length).toString('hex');
  const encryptedPem=Buffer.from(privateKey,'ascii');
  fail(encryptedPem.toString('ascii').startsWith('-----BEGIN ENCRYPTED PRIVATE KEY-----\n'),
    'Expected encrypted PKCS#8 PEM');
  return {encryptedPem,publicPin};
}

function validateNewKeyDirectory(dir) {
  fail(typeof dir==='string'&&isAbsolute(dir)&&!dir.includes('\0'),'Expected an absolute local key directory');
  if(process.platform==='win32') {
    fail(/^[A-Za-z]:[\\/]/.test(dir),'Expected an ordinary local drive path');
    for(const part of dir.slice(3).split(/[\\/]/))
      fail(part&&part!=='.'&&part!=='..'&&!/[ .]$|[:~\x00-\x1f]/.test(part),'Unsafe key directory component');
  } else fail(!dir.split('/').some(p=>p==='.'||p==='..'),'Unsafe key directory component');
  const full=resolve(dir);
  fail(!existsSync(full),'Key directory already exists; refusing to overwrite');
  const install=join(homedir(),'AppData','Local','app.otormund.vodkarebirth');
  const parts=full.toLowerCase().split(/[\\/]/);
  fail(!parts.includes('app.otormund.vodkarebirth')&&!overlaps(install,full)&&!overlaps(full,install),'Key directory must be separate from Rebirth installation');
  fail(!parts.some(p=>p==='logs'||p==='log'||p==='target'||p.startsWith('rebirth-release-')),
    'Key directory must stay outside log, build and release staging directories');
  const present=p=>!!lstatSync(p,{throwIfNoEntry:false});
  let cursor=dirname(full);
  for(;;){
    const meta=lstatSync(cursor);
    fail(meta.isDirectory()&&!meta.isSymbolicLink()&&samePath(realpathSync(cursor),cursor),'Redirected/link key directory ancestor');
    fail(!present(join(cursor,'.git'))&&!(present(join(cursor,'HEAD'))&&present(join(cursor,'objects'))&&present(join(cursor,'refs'))),'Key directory cannot be inside a repository');
    fail(!/^rebirth-release-(?:stage|unsigned|signed)-/i.test(basename(cursor)),'Key directory cannot be inside release assets');
    const parent=dirname(cursor); if(samePath(cursor,parent))break; cursor=parent;
  }
  fail(!/^rebirth-release-(?:stage|unsigned|signed)-/i.test(basename(full)),'Key directory cannot be a release asset folder');
  return full;
}
function exclusiveFile(path,bytes){
  const fd=openSync(path,'wx',0o600);
  try {writeFileSync(fd,bytes);fsyncSync(fd);} finally {closeSync(fd);}
}

/** Exclusive new folder, key never in a repo, no copy of plaintext private material. */
export function writeOwnerKey(directory,passphrase){
  const dir=validateNewKeyDirectory(directory);
  const {encryptedPem,publicPin}=createEncryptedKey(passphrase);
  mkdirSync(dir,{mode:0o700});
  const meta=lstatSync(dir);
  fail(meta.isDirectory()&&!meta.isSymbolicLink()&&samePath(realpathSync(dir),dir),'Unexpected key directory identity');
  const privateKeyPath=join(dir,'vodka-rebirth-ed25519.pk8.pem');
  exclusiveFile(privateKeyPath,encryptedPem);
  exclusiveFile(join(dir,'update-public-key.hex'),Buffer.from(publicPin+'\n','ascii'));
  return {privateKeyPath,publicPin};
}

async function main(){
  fail(process.argv.length===3&&process.argv[2]==='keygen','Usage: node tools/rebirth/release-key.mjs keygen (interactive owner terminal)');
  const directory=join(homedir(),'Documents','Vodka-Rebirth-Keys');
  validateNewKeyDirectory(directory);
  process.stderr.write(`Create a new encrypted release key in ${directory}. Keep a separate encrypted backup.\n`);
  let pass,repeat;
  try{
    pass=await readSecret('Choose a release passphrase (at least 16 bytes): ');
    repeat=await readSecret('Repeat the passphrase: ');
    fail(pass.length===repeat.length&&timingSafeEqual(pass,repeat),'Passphrases do not match');
    const result=writeOwnerKey(directory,pass);
    // Only public information is printed. The key file is encrypted on disk.
    process.stdout.write(`Encrypted key created: ${result.privateKeyPath}\nPublic pin: ${result.publicPin}\n`);
  } finally {pass?.fill(0);repeat?.fill(0);}
}
if(process.argv[1]&&samePath(process.argv[1],fileURLToPath(import.meta.url))) {
  main().catch(error=>{console.error(error.message);process.exitCode=1;});
}
