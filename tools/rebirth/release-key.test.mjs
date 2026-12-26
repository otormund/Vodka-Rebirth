import test from 'node:test';
import assert from 'node:assert/strict';
import { createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import { PassThrough, Writable } from 'node:stream';
import { mkdtempSync, readFileSync, existsSync, mkdirSync, symlinkSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir, homedir } from 'node:os';
import { createEncryptedKey, writeOwnerKey, readSecret } from './release-key.mjs';

const password=()=>Buffer.from('fixture-long-passphrase-not-owner-secret');
test('generated key is encrypted PKCS8 Ed25519 and the public pin matches',()=>{
  const pass=password();
  const { encryptedPem, publicPin }=createEncryptedKey(pass);
  assert.match(encryptedPem.toString('ascii'),/^-----BEGIN ENCRYPTED PRIVATE KEY-----/);
  assert.match(publicPin,/^[0-9a-f]{64}$/);
  assert.throws(()=>createPrivateKey({key:encryptedPem,format:'pem',passphrase:Buffer.from('wrong')}));
  const key=createPrivateKey({key:encryptedPem,format:'pem',passphrase:pass});
  assert.equal(key.asymmetricKeyType,'ed25519');
  const pub=createPublicKey(key), der=pub.export({type:'spki',format:'der'});
  assert.equal(der.subarray(-32).toString('hex'),publicPin);
  const data=Buffer.from('fixture manifest');
  assert.equal(verify(null,data,pub,sign(null,data,key)),true);
  assert.throws(()=>createEncryptedKey(Buffer.from('short')), /at least 16/);
});

test('key generation is exclusive, outside a repository, with no unencrypted key output',t=>{
  // Temporary fixture only; never the actual author key directory.
  const parent=realpathSync(process.platform==='win32'?join(homedir(),'AppData','Local','Temp'):tmpdir());
  const root=mkdtempSync(join(parent,'rebirth-key-fixture-'));
  t.after(()=>{assert.equal(realpathSync(root),root);assert.ok(root.startsWith(join(parent,'rebirth-key-fixture-')));rmSync(root,{recursive:true,force:true});});
  const dir=join(root,'author-key');
  const result=writeOwnerKey(dir,password());
  assert.equal(result.privateKeyPath,join(dir,'vodka-rebirth-ed25519.pk8.pem'));
  assert.equal(readFileSync(result.privateKeyPath,'ascii').startsWith('-----BEGIN ENCRYPTED PRIVATE KEY-----'),true);
  assert.equal(readFileSync(join(dir,'update-public-key.hex'),'ascii').trim(),result.publicPin);
  assert.throws(()=>writeOwnerKey(dir,password()), /already exists|EEXIST/);
  const repo=join(root,'repo'); mkdirSync(repo); mkdirSync(join(repo,'.git'));
  assert.throws(()=>writeOwnerKey(join(repo,'keys'),password()), /repository/);
  assert.equal(existsSync(join(repo,'keys')),false);
  const bare=join(root,'bare'); mkdirSync(bare); mkdirSync(join(bare,'objects')); mkdirSync(join(bare,'refs')); writeFileSync(join(bare,'HEAD'),'ref: refs/heads/main\n');
  assert.throws(()=>writeOwnerKey(join(bare,'keys'),password()), /repository/);
  for(const name of ['logs','log','target','rebirth-release-stage-test']){
    const folder=join(root,name); mkdirSync(folder);
    assert.throws(()=>writeOwnerKey(join(folder,'keys'),password()), /log|build|release/);
    assert.equal(existsSync(join(folder,'keys')),false);
  }
  const target=join(root,'redirected'); mkdirSync(target);
  const alias=join(root,'alias'); symlinkSync(target,alias,process.platform==='win32'?'junction':'dir');
  assert.throws(()=>writeOwnerKey(join(alias,'keys'),password()), /redirect|link/i);
  assert.equal(existsSync(join(target,'keys')),false);
});

test('hidden prompt never echoes a synthetic secret and restores terminal mode',async()=>{
  const input=new PassThrough(); input.isTTY=true; input.isRaw=false;
  input.setRawMode=raw=>{input.isRaw=raw;};
  let shown=''; const output=new Writable({write(chunk,_enc,done){shown+=chunk.toString(); done();}});
  output.isTTY=true; output.columns=80;
  const pending=readSecret('Passphrase: ',{input,output});
  input.write('fixture-secret\r');
  const data=await pending;
  assert.equal(data.toString(),'fixture-secret');
  assert.equal(shown,'Passphrase: \n');
  assert.equal(input.isRaw,false);
  await assert.rejects(readSecret('Not a TTY: ',{input:new PassThrough(),output}),/interactive terminal/);
});

test('hidden prompt restores raw mode on cancellation and prompt output failure',async()=>{
  const makeInput=()=>{const input=new PassThrough();input.isTTY=true;input.isRaw=false;input.setRawMode=raw=>{input.isRaw=raw;};return input;};
  const sink=()=>{const output=new Writable({write(_chunk,_encoding,done){done();}});output.isTTY=true;output.columns=80;return output;};
  const input=makeInput(),output=sink();
  const pending=readSecret('Cancelled: ',{input,output});input.write('\u0003');
  await assert.rejects(pending,/cancelled/);assert.equal(input.isRaw,false);
  const input2=makeInput(),output2=sink();output2.write=()=>{throw Error('Synthetic terminal output failure');};
  await assert.rejects(readSecret('Fail: ',{input:input2,output:output2}),/terminal/);
  assert.equal(input2.isRaw,false);
  assert.equal(input2.listenerCount('keypress'),0);
});
