import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { frames, compare, runtime } from './perf.mjs';

const header = 'frame_id,end_ms';
const csv = (a) => [header, ...a.map((n,i) => (i+4)+','+n)].join('\n');
const increasing = (n,step) => csv(Array.from({length:n+1}, (_,i)=>i*step));
const meta = {build:'baseline', route:'same roads', scene:'start/end marks', settings:'fixed high 1080p FG off', hardware:'GPU driver + power', cache:'warm', source:'engine base-frame completion', frameKind:'base'};
test('one initial anchor; true mean FPS, median, nearest-rank tails, inclusive hitches', () => {
  const r=frames(csv([0,10,30,60,130]));
  assert.equal(r.intervals,4); assert.equal(r.medianMs,25); assert.equal(r.p95Ms,70);
  assert.equal(r.p99Ms,70); assert.equal(r.hitches65ms,1); assert.equal(r.meanFps,30.769);
  assert.equal(frames(csv([50,115])).hitches65ms,1);
});
test('no FPS for gap, reordering, duplicate or unsafe timestamp', () => {
  for (const rows of ['1,10\n3,20','1,10\n1,20','1,10\n2,10','1,10\n2,9','1,\n2,50','1,Infinity\n2,50','1,10','-1,10\n0,20','1,1e99\n2,2e99','1,7\n2,8,9'])
    assert.throws(()=>frames(header+'\n'+rows));
  assert.throws(()=>frames('display_id,end_ms\n1,0\n2,16'));
});
test('gate paired comparison on source, conditions, duration and sufficient intervals', () => {
  const a=increasing(100,20), b=increasing(103,19.5);
  const c=compare(a,meta,b,{...meta,build:'candidate'}); assert.equal(c.delta.p95Ms,-0.5); assert.equal(c.delta.meanFps,1.282); assert.deepEqual(c.matchedConditions,Object.fromEntries(Object.entries(meta).filter(([k])=>k!=='build')));
  for (const changes of [{cache:'cold'},{source:'overlay'},{route:'new road'},{frameKind:'display'},{hardware:''}])
    assert.throws(()=>compare(a,meta,b,{...meta,...changes}));
  assert.throws(()=>compare(a,meta,increasing(100,30),meta));
  assert.throws(()=>compare(increasing(9,20),meta,increasing(9,20),meta));
});
test('native signals: signed interval minimum distinct from rounded point; no inferred FPS', () => {
  const r=runtime([
    '2026-01-01T08:00:01.000Z INFO gpu: card memory summary card_mb=4900 budget_mb=5300 budget_samples=120 at_budget_samples=1 min_headroom_mb=-1',
    '2026-01-01T08:00:06.000Z DEBUG dstorage requests, last 5.0 s: 20 (8.2 MB of destination; file sources 19, memory 1), failed 1; by kind: plain 20',
    '2026-01-01T08:00:46.000Z INFO the title reported 144 fps',
  ].join('\n'));
  assert.equal(r.memory.peakCardMiB,4900); assert.equal(r.memory.minWindowHeadroomMiB,-1); assert.equal(r.memory.atBudgetSamples,1);
  assert.equal(r.storage.destinationMB,8.2); assert.equal(r.storage.requests,20); assert.equal(r.storage.failed,1);
  assert.equal(r.fps,null); assert.equal(r.memory.secondsSinceLastAtLogEnd,45); assert.equal(r.storage.secondsSinceLastAtLogEnd,40);
});
test('missing, invalid, zero budget, mixed or missing timestamps and fake fields stay unknown', () => {
  assert.equal(runtime('GPU: 123fps').memory.peakCardMiB,null);
  const r=runtime('card memory summary card_mb=100 budget_mb=0\ncard memory summary card_mb=200 budget_mb=400 budget_samples=0 min_headroom_mb=-999');
  assert.equal(r.memory.validBudgetRows,1); assert.equal(r.memory.minWindowHeadroomMiB,null); assert.equal(r.memory.atBudgetSamples,null); assert.equal(r.memory.secondsSinceLastAtLogEnd,null);
  assert.equal(runtime('card memory summary card_mb=12.5 budget_mb=199').memory.validBudgetRows,0);
  assert.equal(runtime('card memory summary card_mb=5 card_mb=7 budget_mb=10').memory.validBudgetRows,0);
  assert.equal(runtime('card memory summary card_mb=30 budget_mb=35').storage.requests,null);
  assert.equal(runtime('dstorage requests, last 5.0 s: 20 (8.2 MB of destination; file sources 20, memory 0), failed 0; by kind: plain').memory.peakCardMiB,null);
});
test('CLI rejects reusing an output file and report contains no raw chat/path/log text', t => {
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'rebirth-fixture-')); t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  const input=path.join(dir,'runtime.log'), output=path.join(dir,'report.json');
  fs.writeFileSync(input,'card memory summary card_mb=5 budget_mb=10\nprivate-must-not-appear');
  const run=(args)=>spawnSync(process.execPath,[fileURLToPath(new URL('./perf.mjs',import.meta.url)),...args],{encoding:'utf8'});
  assert.equal(run(['log',input,'--out',output]).status,0); const saved=fs.readFileSync(output,'utf8');
  assert.doesNotMatch(saved,/private-must-not-appear/); assert.equal(JSON.parse(saved).memory.peakCardMiB,5);
  assert.notEqual(run(['log',input,'--out',output]).status,0); assert.equal(fs.readFileSync(output,'utf8'),saved);
  assert.notEqual(run(['log',input,'--out',input]).status,0);
});

test('exact decimal endpoints make the 65 ms hitch threshold inclusive', () => {
  const r=frames(csv(['63.003','128.003','193.002','258.003']));
  assert.equal(r.hitches65ms,2);
  assert.equal(r.maxMs,65.001);
  assert.equal(r.durationMs,195);
  assert.equal(frames(csv(['9007199254739.991','9007199254740.991'])).durationMs,1);
  assert.throws(()=>frames(csv(['63.0001','128.0001'])),/precision|Malformed/);
  assert.throws(()=>frames(csv(['9007199254740.990','9007199254740.992'])),/endpoint/);
});
const titleWindow = (n, total, [shortest, median, p95, p99, longest]) =>
  `times between presents over ${n} frames: shortest ${shortest} ms, median ${median}, 95th percentile ${p95}, 99th ${p99}, longest ${longest}; change from one to the next: median 0.5 ms, 95th percentile 1.0, largest 2.5; total interval ${total} us`;
const titleA = titleWindow(150,5000000,['30.0','33.3','35.0','38.0','45.0']);
const titleB = titleWindow(200,5000000,['20.0','25.0','30.0','33.0','40.0']);

test('host title intervals use matched weighted window totals without claiming rendered or generated FPS', () => {
  const r=runtime([
    `2026-01-01T08:00:05.000Z INFO larp_gpu::host: ${titleA} adaptive_wait_us=200`,
    '2026-01-01T08:00:06.000Z INFO DLSS frame generation: running status=0x0 presented_each=2',
    `2026-01-01T08:00:10.000Z INFO larp_gpu::host: ${titleB}`,
    '2026-01-01T08:00:12.000Z INFO 99.0 fps, 10.1 ms/frame',
  ].join('\n'));
  const title=r.titlePresentIntervals;
  assert.equal(r.fps,null);
  assert.equal(title.rows,2); assert.equal(title.validRows,2);
  assert.equal(title.reportedIntervals,350); assert.equal(title.reportedTotalIntervalUs,10000000);
  assert.equal(title.meanIntervalsPerSecond,35); assert.equal(title.meanIntervalMs,28.571);
  assert.equal(title.worstReportedWindowP95Ms,35); assert.equal(title.worstReportedWindowP99Ms,38);
  assert.equal(title.longestReportedIntervalMs,45);
  assert.equal(title.maxObservedGapSec,5); assert.equal(title.secondsSinceLastAtLogEnd,2);
  assert.match(title.measurement,/present-loop|present-call/i);
  assert.match(title.measurement,/not.*GPU|not.*rendered/i);
  assert.match(title.measurement,/generated|scanout/i);
  assert.ok(!('p95Ms' in title) && !('p99Ms' in title), 'window tails cannot be pooled');
  assert.ok(!('generatedFps' in title));
});

test('title interval windows reject invalid and repeated data instead of inventing inferred cadence', () => {
  const invalid = [
    titleA.replace('150 frames','1 frames'), titleA.replace('5000000 us','0 us'),
    titleA.replace('5000000 us','9007199254740992 us'), titleA.replace('median 33.3','median 29.0'),
    titleA.replace('5000000 us','1000000 us'), titleA.replace('largest 2.5','largest 0.5'),
    `${titleA} ${titleA}`, titleA.replace('95th percentile 35.0','95th percentile NaN'),
  ];
  const r = runtime([
    `2026-01-01T08:00:05.000Z ${titleA}`,
    `2026-01-01T08:00:05.000Z ${titleA}`,
    ...invalid.map((line,i) => `2026-01-01T08:00:${String(i+11).padStart(2,'0')}.000Z ${line}`),
    '[logging: dropped 3 events while output was slow]',
  ].join('\n'));
  const title=r.titlePresentIntervals;
  assert.equal(title.rows,invalid.length+2); assert.equal(title.validRows,1);
  assert.equal(title.reportedIntervals,150); assert.equal(title.meanIntervalsPerSecond,30);
  assert.equal(title.secondsSinceLastAtLogEnd,null);
  assert.ok(r.warnings.some(w=>/malformed|unavailable/i.test(w)));
  assert.ok(r.warnings.some(w=>/logging.*coverage/i.test(w)));
  const empty=runtime('DLSS frame generation: running presented_each=2');
  assert.equal(empty.titlePresentIntervals.validRows,0);
  assert.equal(empty.titlePresentIntervals.meanIntervalsPerSecond,null);
  assert.equal(empty.fps,null);
});

test('untimed and reversed title reports do not claim continuous timestamp coverage', () => {
  const untimed=runtime([titleA,titleB].join('\n')).titlePresentIntervals;
  assert.equal(untimed.validRows,2); assert.equal(untimed.untimedRows,2);
  assert.equal(untimed.maxObservedGapSec,null); assert.equal(untimed.secondsSinceLastAtLogEnd,null);
  const reversed=runtime([`2026-01-01T08:00:10Z ${titleA}`,`2026-01-01T08:00:05Z ${titleB}`].join('\n'));
  assert.equal(reversed.titlePresentIntervals.validRows,1);
  assert.equal(reversed.titlePresentIntervals.maxObservedGapSec,null);
  assert.equal(reversed.titlePresentIntervals.secondsSinceLastAtLogEnd,null);
});
test('launcher stdout/stderr wrapper preserves Rust timestamps and logger loss notices', () => {
  const r = runtime([
    `[stderr] 2026-01-01T08:00:05.000Z INFO larp_gpu::host: ${titleA}`,
    `[stdout] 2026-01-01T08:00:10.000Z INFO larp_gpu::host: ${titleB}`,
    '[stderr] 2026-01-01T08:00:12.000Z INFO gpu: card memory summary card_mb=5 budget_mb=10',
    '[stdout] [logging: dropped 3 events while output was slow]',
  ].join('\n'));
  assert.equal(r.titlePresentIntervals.timedRows,2);
  assert.equal(r.titlePresentIntervals.untimedRows,0);
  assert.equal(r.titlePresentIntervals.maxObservedGapSec,5);
  assert.equal(r.titlePresentIntervals.secondsSinceLastAtLogEnd,null);
  assert.equal(r.memory.timedRows,1);
  assert.equal(r.reportedDroppedLogEvents,3);
  assert.ok(r.warnings.some(w=>/logging.*coverage/i.test(w)));
});

test('wrapped and bare repeats/reversed timestamps are rejected, not arbitrary prefixes promoted', () => {
  const r=runtime([
    `2026-01-01T08:00:05.000Z ${titleA}`,
    `[stderr] 2026-01-01T08:00:05.000Z ${titleA}`,
    `[stdout] 2026-01-01T08:00:04.000Z ${titleB}`,
  ].join('\n'));
  assert.equal(r.titlePresentIntervals.validRows,1);
  assert.equal(r.titlePresentIntervals.timedRows,1);
  assert.equal(r.titlePresentIntervals.maxObservedGapSec,null);
  assert.equal(r.titlePresentIntervals.secondsSinceLastAtLogEnd,null);
  assert.ok(r.warnings.some(w=>/timestamp order reversed/i.test(w)));
  for(const prefix of ['[arbitrary] ','[stderr] [stdout] ','[STDERR] ']) {
    const unknown=runtime(`${prefix}2026-01-01T08:00:05.000Z ${titleA}`);
    assert.equal(unknown.titlePresentIntervals.timedRows,0);
    assert.equal(unknown.titlePresentIntervals.untimedRows,1);
    assert.equal(unknown.titlePresentIntervals.secondsSinceLastAtLogEnd,null);
  }
});
test('async logger loss is visible even before the first timestamp, not attributed to a subsystem', () => {
  const r=runtime([
    '[logging: dropped 7 events while output was slow]',
    '2026-01-01T08:00:02.000Z INFO gpu: card memory summary card_mb=10 budget_mb=20',
    '[logging: dropped 3 events while output was slow]',
    '2026-01-01T08:00:07.000Z DEBUG dstorage requests, last 5.0 s: 2 (3.0 MB of destination; file sources 2, memory 0), failed 0; by kind: plain',
  ].join('\n'));
  assert.equal(r.reportedDroppedLogEvents,10);
  assert.ok(r.warnings.some(w=>/logging.*coverage/i.test(w)));
  assert.equal(r.memory.validBudgetRows,1);assert.equal(r.memory.atBudgetSamples,null);
  assert.equal(r.storage.failed,0);assert.equal(r.storage.requests,2);
  assert.equal(runtime('nothing').reportedDroppedLogEvents,0);
});
