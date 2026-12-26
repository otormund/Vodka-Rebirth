import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, mkdirSync, rmSync, symlinkSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { parseArgs, readPins, inspectCrates, scanNpmLock, profileArgs, checkPE, stateId, verifyChild, cleanupStage, frontendInputs } from './build.mjs';

const hash = x => createHash('sha256').update(x).digest('hex');
const src = 'registry+https://github.com/rust-lang/crates.io-index';
const lock = (sum,source=src) => 'version = 4\n[[package]]\nname = "mine"\nversion = "1.0.0"\nsource = "'+source+'"\nchecksum = "'+sum+'"\n';
const pkg = {name:'mine', version:'1.0.0', source:src};
test('check/debug/release are the only entry points and no shell switches are forwarded', () => {
  assert.equal(parseArgs(['check']).mode,'check'); assert.equal(parseArgs(['release','--build-id','123456789abc-20261225180000']).mode,'release');assert.equal(parseArgs(['debug','--clean']).clean,true);assert.throws(()=>parseArgs(['check','--clean']));
  for(const args of [[],['build'],['debug','--force'],['release','debug']]) assert.throws(()=>parseArgs(args));
});
test('release and debug use native offline launcher only, never Tauri installers or engine',()=>{
  const a=profileArgs('release'), b=profileArgs('debug');
  assert.ok(a.includes('--release')); assert.ok(!b.includes('--release'));
  for(const arr of [a,b]) for(const value of ['build','--locked','--offline','--bin','vodka-rebirth-launcher']) assert.ok(arr.includes(value));
});
test('trusted pinset rejects changed lock bytes even if lock syntax stays valid',()=>{
  assert.throws(()=>readPins({'launcher/src-tauri/Cargo.lock':Buffer.from('version = 4\n')}),/pin|lock/i);
});
test('registry archive required for native metadata graph, corruption and foreign source fail closed',()=>{
  const tmp=mkdtempSync(join(tmpdir(),'rebirth-build-test-'));
  try {
    const d=join(tmp,'index.crates.io-a1');mkdirSync(d);const f=join(d,'mine-1.0.0.crate');
    assert.throws(()=>inspectCrates(lock(hash('ok')),[pkg],tmp),/missing/i);
    writeFileSync(f,'ok');assert.equal(inspectCrates(lock(hash('ok')),[pkg],tmp).verified,1);
    writeFileSync(f,'bad');assert.throws(()=>inspectCrates(lock(hash('ok')),[pkg],tmp),/mismatch/i);
    assert.throws(()=>inspectCrates(lock(hash('ok'),'git+https://invalid'),[pkg],tmp),/source/i);
    writeFileSync(f,'ok');assert.throws(()=>inspectCrates(lock(hash('ok')), [{...pkg,name:'other'}],tmp),/lock/i);
  }finally{rmSync(tmp,{force:true,recursive:true})}
});
test('pnpm registry package entries must have a SHA512 integrity for every entry',()=>{
  const sri='sha512-'+Buffer.alloc(64,1).toString('base64');
  const ok="packages:\n  x@1.0.0:\n    resolution: {integrity: "+sri+"}\nsnapshots:\n  x@1.0.0: {}\n";
  assert.equal(scanNpmLock(ok),1);assert.throws(()=>scanNpmLock(ok.replace(sri,'sha1-xx')),/integrity/i);
  assert.throws(()=>scanNpmLock(ok.replace('snapshots:',"  y@1.0.0:\n    resolution: {tarball: file:other}\nsnapshots:")),/integrity/i);
});
test('an x64 PE is distinguished from bad bytes and ARM builds',()=>{
  const b=Buffer.alloc(144);b.write('MZ');b.writeUInt32LE(64,60);b.write('PE\0\0',64);b.writeUInt16LE(0x8664,68);
  checkPE(b);b.writeUInt16LE(0xaa64,68);assert.throws(()=>checkPE(b),/x64/i);assert.throws(()=>checkPE(Buffer.alloc(20)));
});
test('a filename cannot escape its build workspace',()=>{
  const root=join(tmpdir(),'work');assert.equal(verifyChild(root,join(root,'new')),join(root,'new'));
  for(const p of [root,join(tmpdir(),'work-old','x')])assert.throws(()=>verifyChild(root,p));
});
test('cleanup removes a temporary stage, never the external target of its junction',()=>{
  const tmp=mkdtempSync(join(tmpdir(),'rebirth-cleanup-test-')), stage=join(tmp,'rebirth-stage-owned'), elsewhere=join(tmp,'protected');
  try{mkdirSync(stage);mkdirSync(elsewhere);writeFileSync(join(elsewhere,'sentinel'),'keep');symlinkSync(elsewhere,join(stage,'junction'),'junction');
    assert.throws(()=>cleanupStage(tmp,elsewhere));cleanupStage(tmp,stage);assert.ok(!existsSync(stage));assert.ok(existsSync(join(elsewhere,'sentinel')));
  }finally{rmSync(tmp,{recursive:true,force:true})}
});
test('tracked diff changes and untracked byte changes invalidate dirty provenance',()=>{
  const p={commit:'c',status:'s',diff:'d',untracked:[['x','h']]};
  assert.equal(stateId(p),stateId({...p}));assert.notEqual(stateId(p),stateId({...p,diff:'d2'}));
  assert.notEqual(stateId(p),stateId({...p,untracked:[['x','h2']]}));
});

test('frontend provenance refuses ignored/untracked build inputs, hashes admitted bytes and requires tracked root inputs',()=>{
  const tmp=mkdtempSync(join(tmpdir(),'rebirth-inputs-test-'));
  try {
    function git(...args){const result=spawnSync('git',args,{cwd:tmp,windowsHide:true});assert.equal(result.status,0,result.stderr?.toString())}
    git('init','-q');mkdirSync(join(tmp,'launcher','public'),{recursive:true});mkdirSync(join(tmp,'launcher','src'),{recursive:true});
    writeFileSync(join(tmp,'.gitignore'),'*.rpf\n*.zip\n');
    for(const file of ['package.json','pnpm-lock.yaml','pnpm-workspace.yaml','index.html','tsconfig.json','public/a.txt','src/a.ts'])writeFileSync(join(tmp,'launcher',file),'content');
    git('add','--','.gitignore','launcher');
    const before=frontendInputs(tmp);
    assert.equal(before.files.length,7);
    writeFileSync(join(tmp,'launcher','public','a.txt'),'new content');assert.notEqual(frontendInputs(tmp).sha256,before.sha256);
    // New nonignored source files are accounted for in the debug digest.
    writeFileSync(join(tmp,'launcher','src','b.ts'),'new source');assert.equal(frontendInputs(tmp).files.length,8);
    const hidden=join(tmp,'launcher','public','private.rpf');writeFileSync(hidden,'private');assert.throws(()=>frontendInputs(tmp),/ignored|unlisted|unapproved/i);rmSync(hidden);
    const outside=join(tmp,'outside');mkdirSync(outside);writeFileSync(join(outside,'bad.txt'),'do not read');const link=join(tmp,'launcher','public','junction');symlinkSync(outside,link,'junction');
    assert.throws(()=>frontendInputs(tmp),/redirect|link/i);rmSync(link);
    git('rm','--cached','--quiet','--','launcher/index.html');assert.throws(()=>frontendInputs(tmp),/tracked/i);
  }finally{rmSync(tmp,{recursive:true,force:true})}
});
