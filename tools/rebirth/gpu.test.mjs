import {test} from 'node:test';
import assert from 'node:assert/strict';
import {parseGpu,collectGpu} from './gpu.mjs';
test('NVIDIA fields are whole-adapter values, not per-process, not DXGI headroom or FPS',async()=>{
  const s=parseGpu('0, 83, 4123, 6144\n',0);
  assert.deepEqual(s,{utilizationPct:83,usedMiB:4123,totalMiB:6144});
  assert.throws(()=>parseGpu('1, 0, 400, 500',0)); assert.throws(()=>parseGpu('0,101,0,20',0));
  assert.throws(()=>parseGpu('0, N/A, 10, 20',0)); assert.throws(()=>parseGpu('0,2,21,20',0));
  assert.throws(()=>parseGpu('0,2,10,20\n1,2,10,20',0));
});
test('bounded virtual capture, missing samples are not zeros',async()=>{
  let now=0, i=0; const times=[0,1000,2000];
  const result=await collectGpu(0,3,{time:()=>now,sleep:async d=>{now+=d;},query:async()=>++i===2?'0,N/A,1,6':'0,75,3,6'});
  assert.deepEqual(result.samples.map(s=>s.tMs),times);
  assert.equal(result.expected,3); assert.equal(result.valid,2); assert.equal(result.medianUtilizationPct,75);assert.equal(result.maxValidGapMs,2000);
  assert.equal(result.samples[1].usedMiB,null);
  await assert.rejects(collectGpu(-1,3,{}));await assert.rejects(collectGpu(0,241,{}));
});
test('falls behind: never bursts to catch up or extends the capture',async()=>{
  let now=0, calls=0;
  const r=await collectGpu(0,5,{time:()=>now,sleep:async d=>{now+=d;},query:async()=>{calls++;now+=2600;return '0,20,2,6';}});
  assert.equal(calls,2);assert.equal(r.expected,5);assert.equal(r.skipped,3); assert.equal(r.valid,2);
  assert.ok(r.samples[0].tMs>=2600);assert.ok(r.samples[1].tMs>=5600);
});
