import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {makeQaReceipt,parseQaArgs} from './local-qa.mjs';
import * as qa from './local-qa.mjs';
import {mkdtempSync,mkdirSync,writeFileSync,linkSync,unlinkSync,rmdirSync} from 'node:fs';
import {join,resolve,dirname} from 'node:path';
import {tmpdir} from 'node:os';

const id='qa-0123456789ab-20261225123456';
const state='a'.repeat(64), sha=b=>createHash('sha256').update(b).digest('hex');
const shadow='shader-replace/191ecaed66eea3b1.compute.dxil';
const od='shader-replace/nvidia-od/191ecaed66eea3b1.compute.dxil';
const views='shader-replace/191ecaed66eea3b1.compute.views';
function pe(marker=id,extra=''){
  const b=Buffer.alloc(512);b.write('MZ');b.writeUInt32LE(64,60);b.write('PE\0\0',64);
  b.writeUInt16LE(0x8664,68);b.writeUInt16LE(1,70);b.writeUInt16LE(2,84);b.writeUInt16LE(0x20b,88);
  b.write('app.otormund.vodkarebirth;VODKA-BUILD-ID:dev;VODKA-REBIRTH-LOCAL-QA:'+marker+';'+extra,128);
  return b;
}
function fixture(){
  const core=pe(), launcher=pe(id,'launcher'), dxil=Buffer.concat([Buffer.from('DXBC'),Buffer.alloc(40)]);
  const variant=Buffer.from(dxil);variant[39]=1;
  return {id,sourceStateSha256:state,expectedCoreSha256:sha(core),core,launcher,
    shaderPaths:[shadow,od,views].sort(),
    shaders:new Map([[views,Buffer.from('views')],[shadow,dxil],[od,variant]])};
}
test('exact canonical ASCII receipt from actual reviewed QA core + launcher and source inventory',()=>{
  const f=fixture(),raw=makeQaReceipt(f);
  const paths=[...f.shaderPaths,'vodka.exe','vodka-rebirth-launcher.exe'].sort();
  const files=new Map([...f.shaders,['vodka.exe',f.core],['vodka-rebirth-launcher.exe',f.launcher]]);
  assert.equal(raw.toString(), JSON.stringify({schema:1,kind:'rebirth-local-qa',qa_id:id,build_id:'dev',
      source_state_sha256:state,files:paths.map(path=>({path,size:files.get(path).length,sha256:sha(files.get(path))}))})+'\n');
});
test('refuse wrong core pin, wrong marker, release marker, conflicting QA marker, ARM and bad source evidence',()=>{
  for(const patch of [
    {expectedCoreSha256:'b'.repeat(64)},{launcher:pe('qa-1123456789ab-20261225123456')},
    {launcher:pe(id,'VODKA-BUILD-ID:0123456789ab-20261225123456;')},
    {launcher:pe(id,'VODKA-REBIRTH-LOCAL-QA:qa-1123456789ab-20261225123456;')},
    {launcher:(()=>{const b=pe();b.writeUInt16LE(0xaa64,68);return b})()},
    {id:'qa-0123456789ab-99999999999999'},{sourceStateSha256:'bad'}
  ])assert.throws(()=>makeQaReceipt({...fixture(),...patch}));
});
test('refuse missing, extra, invalid, empty or mismatched expected shader files',()=>{
  for(const mutate of [
    f=>f.shaders.delete(od),
    f=>f.shaders.set('shader-replace/evil.dll',Buffer.from([1])),
    f=>f.shaders.set(views,Buffer.alloc(0)),
    f=>f.shaders.set(shadow,Buffer.alloc(40)),
    f=>{f.shaderPaths.push('shader-replace/evil.dll');f.shaders.set('shader-replace/evil.dll',Buffer.from([1]))},
    f=>f.shaderPaths.push(shadow)
  ]){const f=fixture();mutate(f);assert.throws(()=>makeQaReceipt(f))}
});
test('only explicit local build, no caller-supplied hash, key, identity, install or arbitrary artifact path',()=>{
  assert.deepEqual(parseQaArgs(['build','--pnpm','C:/reviewed/dist/pnpm.mjs']),
    {mode:'build',pnpm:'C:/reviewed/dist/pnpm.mjs'});
  for(const args of [[],['install'],['release'],['build','--fast'],['build','--core-sha256',state],['build','--qa-id',id],
    ['build','--key','key'],['build','--root','C:/other'],['build','--pnpm'],['build','--pnpm','p','--pnpm','q']])
    assert.throws(()=>parseQaArgs(args));
});
test('Cargo known output/deps hardlink is accepted only with exact alias and stable bytes',()=>{
  const home=resolve(tmpdir());const folder=mkdtempSync(join(home,'rebirth-qa-artifact-'));
  assert.equal(dirname(folder),home);
  const profile=join(folder,'release'),deps=join(profile,'deps');mkdirSync(profile);mkdirSync(deps);
  const core=join(profile,'vodka-qa.exe'),alias=join(deps,'vodka_qa.exe'),extra=join(profile,'other.exe');
  try {
    const payload=Buffer.from('fixture artifact');writeFileSync(core,payload);linkSync(core,alias);
    assert.deepEqual(qa.readCargoArtifact(folder,'release','vodka-qa.exe','vodka_qa.exe'),payload);
    linkSync(core,extra);assert.throws(()=>qa.readCargoArtifact(folder,'release','vodka-qa.exe','vodka_qa.exe'),/Cargo output/);
    unlinkSync(extra);unlinkSync(alias);writeFileSync(alias,Buffer.from('unrelated'));
    assert.throws(()=>qa.readCargoArtifact(folder,'release','vodka-qa.exe','vodka_qa.exe'),/Cargo output/);
  } finally {
    for(const file of [extra,alias,core]) {try{unlinkSync(file)}catch(e){if(e.code!=='ENOENT')throw e}}
    rmdirSync(deps);rmdirSync(profile);rmdirSync(folder);
  }
});