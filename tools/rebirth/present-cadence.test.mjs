import test from 'node:test';
import assert from 'node:assert/strict';
import { presentCadence } from './present-cadence.mjs';

function fixture({ count=1000, step=59000, start=400000 } = {}) {
  const rows=['# rebirth-present-call-cadence-v1; not GPU completion; utc_anchor_ms=1798150000000',
    'title_present_id,call_entry_us,presentation_epoch'];
  let t=start;
  for(let i=0;i<=count;i++) {
    if(i>0) t+=i===25 ? step+6000 : i===26 ? step-6000 : step;
    rows.push(`${100+i},${t},4`);
  }
  rows.push(`# end=elapsed; rows=${count+1}; missing_ids=0; rejected=0; dropped=0; excluded_edges=0; pending_tail=0`);
  return rows.join('\n')+'\n';
}
test('successful CPU call-entry cadence, with inclusive 65ms hitches and no rendered FPS claim', () => {
  const r=presentCadence(fixture());
  assert.equal(r.schema,'rebirth.present-call-cadence.v1');
  assert.equal(r.intervalCount,1000);
  assert.equal(r.observedSpanMs,59000);
  assert.equal(r.meanSuccessfulDirectPresentCallsPerSecond,16.949);
  assert.equal(r.medianCallEntryIntervalMs,59);
  assert.equal(r.p95CallEntryIntervalMs,59);
  assert.equal(r.p99CallEntryIntervalMs,59);
  assert.equal(r.maxCallEntryIntervalMs,65);
  assert.equal(r.intervalsAtLeast65ms,1);
  assert.equal(r.intervalsAtLeast65msPerMinute,1.017);
  assert.equal(r.renderedFrameFps,null);
  assert.equal(r.physicalScanoutFps,null);
  assert.equal(presentCadence(fixture().replaceAll('\n','\r\n')).intervalCount,1000);
});
test('rejects incomplete or forged footer counters', () => {
  const correct=fixture();
  for (const modified of [
    correct.replace(/^# end=.*\n/m,''),
    correct.trimEnd(),
    correct.replace('end=elapsed','end=early_stop'),
    correct.replace('end=elapsed','end=row_limit'),
    correct.replace('rows=1001','rows=1000'),
    correct.replace('missing_ids=0','missing_ids=1'),
    correct.replace('rejected=0','rejected=1'),
    correct.replace('dropped=0','dropped=1'),
    correct.replace('excluded_edges=0','excluded_edges=1'),
    correct.replace('pending_tail=0','pending_tail=1'),
    correct+'# extra\n',
  ]) assert.throws(()=>presentCadence(modified));
});
test('rejects invalid IDs, duplicate/nonmonotonic stamps, epochs and malformed rows even with good footer', () => {
  const correct=fixture();
  for(const modified of [
    correct.replace('101,459000,4','103,459000,4'),
    correct.replace('101,459000,4','100,459000,4'),
    correct.replace('101,459000,4','101,400000,4'),
    correct.replace('101,459000,4','101,399999,4'),
    correct.replace('101,459000,4','101,459000,5'),
    correct.replace('101,459000,4','101,459000.1,4'),
    correct.replace('101,459000,4','101,60000000,4'),
    correct.replace('100,400000,4','9007199254740992,400000,4'),
    correct.replace('101,459000,4','101,459000,4,extra'),
    correct.replace('not GPU completion','rendered GPU completion'),
    correct.replace('title_present_id','frame_id'),
    correct.replace('101,459000,4','\u0000'),
  ]) assert.throws(()=>presentCadence(modified));
});
test('rejects sparse windows and insufficient observed duration', () => {
  assert.throws(()=>presentCadence(fixture({count:50,step:1180000})));
  assert.throws(()=>presentCadence(fixture({step:50000})));
  assert.throws(()=>presentCadence(fixture({step:57000,start:2000000})));
});
