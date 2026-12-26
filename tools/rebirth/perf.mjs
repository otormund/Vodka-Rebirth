// Dependency-free, offline readers; never dispatches a command to the game.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const LIMIT = 16 * 1024 * 1024;
const MAX_ROWS = 250000;
const round = n => Math.round(n * 1000) / 1000;
function requireThat(ok, message) { if (!ok) throw Error(message); }

function read(file, limit = LIMIT) {
  // Reject UNC/device paths: this is a local input/output tool.
  localPath(file);
  const fd = fs.openSync(file, 'r');
  try {
    const s = fs.fstatSync(fd);
    requireThat(s.isFile() && s.size <= limit, 'Expected a regular file within the size limit');
    const b = Buffer.alloc(s.size);
    let used = 0;
    while (used < b.length) { const n = fs.readSync(fd,b,used,b.length-used,null); if (!n) break; used+=n; }
    requireThat(used===s.size && fs.fstatSync(fd).size===s.size, 'File changed while reading; use a finished capture');
    return new TextDecoder('utf-8',{fatal:true}).decode(b);
  } finally { fs.closeSync(fd); }
}
function localPath(file) {
  requireThat(typeof file==='string' && file.length>0 && !/^[\\/]{2}/.test(file) && !/^\\\\\.\\/.test(file), 'Specify a local file path');
}
function lines(text) {
  const data=text.replace(/^\uFEFF/,'').replace(/\r?\n$/,'');
  requireThat(Buffer.byteLength(data)<=LIMIT && !data.includes('\0'),'Invalid/oversized UTF-8 text');
  const rows=data.split(/\r?\n/);
  requireThat(rows.length<=MAX_ROWS && rows.every(r=>r.length<=65536), 'Too many rows or line longer than 64 KiB');
  return rows;
}
function metadata(data) {
  const keys=['build','route','scene','settings','hardware','cache','source','frameKind'];
  requireThat(data && typeof data==='object' && !Array.isArray(data),'Metadata must be an object');
  for(const k of keys) requireThat(typeof data[k]==='string' && data[k]===data[k].trim() && data[k].length>=1 && data[k].length<=200, 'Invalid metadata: '+k);
  requireThat(data.frameKind==='base','Only explicitly identified base frames are eligible');
  return keys;
}
export function frames(text) {
  const [head,...rows]=lines(text);
  requireThat(head==='frame_id,end_ms' && rows.length>=2,'Need frame_id,end_ms header and two or more base-frame endpoints');
  let first, previousTime, previousId, hitches=0;
  const sorted=[];
  for(const row of rows) {
    // Store endpoints as exact integer microseconds. Floating point subtraction
    // of 128.003 and 63.003 ms otherwise falls just below the 65 ms threshold.
    const m=/^(\d+),(\d+)(?:\.(\d{1,3}))?$/.exec(row);
    requireThat(m,'Malformed base-frame CSV (at most three fractional ms digits)');
    const id=Number(m[1]), whole=Number(m[2]);
    const t=whole*1000+Number((m[3]??'').padEnd(3,'0'));
    requireThat(Number.isSafeInteger(id) && Number.isSafeInteger(whole) && Number.isSafeInteger(t),'Invalid frame ID or endpoint');
    if(previousTime!=null) {
      requireThat(id===previousId+1 && t>previousTime,'Missing, repeated or unordered base-frame endpoint');
      const dt=t-previousTime; sorted.push(dt); if(dt>=65000) hitches++;
    } else { first=t; }
    previousId=id; previousTime=t;
  }
  sorted.sort((a,b)=>a-b);
  const n=sorted.length, duration=previousTime-first, mid=Math.floor(n/2);
  const median=n%2?sorted[mid]:sorted[mid-1]+(sorted[mid]-sorted[mid-1])/2;
  return {intervals:n, durationMs:duration/1000, medianMs:round(median/1000),
    p95Ms:sorted[Math.ceil(.95*n)-1]/1000, p99Ms:sorted[Math.ceil(.99*n)-1]/1000, maxMs:sorted[n-1]/1000,
    meanFps:round(n*1000000/duration), hitches65ms:hitches, hitchesPerMinute:round(hitches*60000000/duration),
    tailCaution:n<100?'Fewer than 100 intervals; treat tails as descriptive only':null};
}
export function compare(aFile,aMeta,bFile,bMeta) {
  const keys=metadata(aMeta); metadata(bMeta);
  for(const k of keys.filter(k=>k!=='build')) requireThat(aMeta[k]===bMeta[k],'Cannot compare unequal '+k);
  const a=frames(aFile), b=frames(bFile);
  requireThat(Math.min(a.intervals,b.intervals)>=100,'Need at least 100 consecutive intervals per leg');
  requireThat(Math.max(a.durationMs,b.durationMs)<=Math.min(a.durationMs,b.durationMs)*1.05,'Measured durations differ by over 5%');
  const delta={};
  for(const k of ['meanFps','medianMs','p95Ms','p99Ms','maxMs','hitchesPerMinute']) delta[k]=round(b[k]-a[k]);
  const matchedConditions=Object.fromEntries(keys.filter(k=>k!=='build').map(k=>[k,aMeta[k]]));
  return {schema:'rebirth.compare.v1', buildA:aMeta.build,buildB:bMeta.build, matchedConditions, a,b,delta,
    interpretation:'B minus A; one matched pair is not evidence of a reproducible improvement.'};
}
function field(row,key,signed=false) {
  const hits=[...row.matchAll(new RegExp('(?:^|\\s)'+key+'=([^\\s,;]+)','g'))];
  if(hits.length!==1 || !(signed?/^-?\d+$/:/^\d+$/).test(hits[0][1])) return null;
  const v=Number(hits[0][1]); return Number.isSafeInteger(v)?v:null;
}
function bump(total,v) {
  const sum=(total??0)+v; requireThat(Number.isSafeInteger(sum),'Counter exceeds safe range'); return sum;
}
function observe(s,t) {
  if(t==null) s.untimed++;
  else { if(s.last!=null) s.gap=Math.max(s.gap,t-s.last); s.last=t; s.timed++; }
}
function coverage(s,end,ordered) {
  return {timedRows:s.timed,untimedRows:s.untimed,
    maxObservedGapSec:ordered && !s.untimed && s.timed>=2 ? round(s.gap/1000) : null,
    secondsSinceLastAtLogEnd:ordered && !s.untimed && end!=null && s.last!=null ? round((end-s.last)/1000) : null};
}
// Exact host Meter report: the counts are intervals between title-loop
// presents, not generated pictures or independent base-frame completions.
// Percentiles/extrema are printed to one decimal place; keep each window's
// tails descriptive, never pool them into a global percentile.
function titlePresentWindow(line) {
  const marker='times between presents over ';
  if(line.indexOf(marker)!==line.lastIndexOf(marker)) return null;
  const hit=/(?:^|\s)times between presents over (\d+) frames: shortest (\d+\.\d) ms, median (\d+\.\d), 95th percentile (\d+\.\d), 99th (\d+\.\d), longest (\d+\.\d); change from one to the next: median (\d+\.\d) ms, 95th percentile (\d+\.\d), largest (\d+\.\d); total interval (\d+) us(?:\s+adaptive_wait_us=\d+)?\s*$/.exec(line);
  if(!hit) return null;
  const [n,shortest,median,p95,p99,longest,stepMedian,stepP95,stepMax,total]=hit.slice(1).map(Number);
  if(!Number.isSafeInteger(n) || n<2 || !Number.isSafeInteger(total) || total<=0) return null;
  const timings=[shortest,median,p95,p99,longest,stepMedian,stepP95,stepMax];
  // The producer stores integer u32 microseconds before printing ms.
  if(!timings.every(v=>Number.isFinite(v)&&v<=4294967.3) || shortest>median || median>p95 || p95>p99 || p99>longest ||
      stepMedian>stepP95 || stepP95>stepMax) return null;
  const mean=total/n/1000;
  if(mean<shortest-0.050000001 || mean>longest+0.050000001) return null;
  return {n,total,p95,p99,longest};
}
export function runtime(text) {
  const m={rows:0,validBudgetRows:0,peakCardMiB:null,minPointHeadroomMiB:null,minWindowHeadroomMiB:null,
    budgetSamples:null,atBudgetSamples:null,rowsWithWindowMinimum:0,rowsWithPressureCounts:0};
  const d={rows:0,validRows:0,requests:null,failed:null,destinationMB:null,reportedSeconds:null};
  const p={rows:0,validRows:0,reportedIntervals:null,reportedTotalIntervalUs:null,
    meanIntervalsPerSecond:null,meanIntervalMs:null,worstReportedWindowP95Ms:null,
    worstReportedWindowP99Ms:null,longestReportedIntervalMs:null};
  const mc={gap:0,last:null,timed:0,untimed:0}, dc={...mc}, pc={...mc}; let end=null, ordered=true, lastLineTimed=false, reportedDroppedLogEvents=0;
  for(const raw of lines(text)) {
    // Launcher logs prefix the original Rust output once with its stream.
    // Strip only that exact wrapper, also preserving wrapped loss notices.
    const line=raw.replace(/\x1b\[[0-9;]*m/g,'').replace(/^\s*\[(?:stderr|stdout)\] /,'');
    const loss=/^\[logging: dropped (\d+) events while output was slow\]$/.exec(line.trim());
    if(loss) reportedDroppedLogEvents=bump(reportedDroppedLogEvents,Number(loss[1]));
    const stamp=/^\s*\[?(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d))/.exec(line);
    const t=stamp && Number.isFinite(Date.parse(stamp[1]))?Date.parse(stamp[1]):null;
    if(line.trim()) lastLineTimed=t!=null;
    if(t!=null){ if(end!=null && t<end) ordered=false; end=t; }
    if(line.includes('times between presents over ')) {
      p.rows++;
      const window=titlePresentWindow(line);
      // A repeated or reversed timestamp is not a fresh title report. No
      // cross-session/duplicate detection is possible for an untimed excerpt.
      if(window && (t==null || pc.last==null || t>pc.last)) {
        p.validRows++; observe(pc,t);
        p.reportedIntervals=bump(p.reportedIntervals,window.n);
        p.reportedTotalIntervalUs=bump(p.reportedTotalIntervalUs,window.total);
        p.worstReportedWindowP95Ms=Math.max(p.worstReportedWindowP95Ms??window.p95,window.p95);
        p.worstReportedWindowP99Ms=Math.max(p.worstReportedWindowP99Ms??window.p99,window.p99);
        p.longestReportedIntervalMs=Math.max(p.longestReportedIntervalMs??window.longest,window.longest);
      }
    }
    if(line.includes('card memory summary')) {
      m.rows++;
      const used=field(line,'card_mb'), budget=field(line,'budget_mb');
      if(used==null || !budget) continue;
      m.validBudgetRows++; observe(mc,t); m.peakCardMiB=Math.max(m.peakCardMiB??used,used);
      const room=budget-used; m.minPointHeadroomMiB=Math.min(m.minPointHeadroomMiB??room,room);
      const samples=field(line,'budget_samples'),at=field(line,'at_budget_samples'),low=field(line,'min_headroom_mb',true);
      if(samples!=null && samples>0) {
        if(at!=null && at<=samples) { m.budgetSamples=bump(m.budgetSamples,samples); m.atBudgetSamples=bump(m.atBudgetSamples,at); m.rowsWithPressureCounts++; }
        if(low!=null) { m.minWindowHeadroomMiB=Math.min(m.minWindowHeadroomMiB??low,low); m.rowsWithWindowMinimum++; }
      }
    }
    if(line.includes('dstorage requests, last ')) {
      d.rows++;
      const hit=/\bdstorage requests, last (\d+(?:\.\d+)?) s: (\d+) \((\d+(?:\.\d+)?) MB of destination; file sources (\d+), memory (\d+)\), failed (\d+); by kind:/.exec(line);
      if(!hit) continue;
      const [sec,n,mb,files,mem,failed]=hit.slice(1).map(Number);
      if(!(sec>0) || ![sec,mb].every(v=>Number.isFinite(v)&&v<=Number.MAX_SAFE_INTEGER) || ![n,files,mem,failed].every(Number.isSafeInteger)) continue;
      d.validRows++; observe(dc,t); d.requests=bump(d.requests,n); d.failed=bump(d.failed,failed);
      d.reportedSeconds=(d.reportedSeconds??0)+sec; d.destinationMB=(d.destinationMB??0)+mb;
    }
  }
  if(d.validRows){d.reportedSeconds=round(d.reportedSeconds);d.destinationMB=round(d.destinationMB);}
  if(p.validRows){
    p.meanIntervalsPerSecond=round(p.reportedIntervals/p.reportedTotalIntervalUs*1000000);
    p.meanIntervalMs=round(p.reportedTotalIntervalUs/p.reportedIntervals/1000);
  }
  const warnings=[];
  if(!m.validBudgetRows) warnings.push('No usable card budget samples');
  if(!d.validRows) warnings.push('No usable DirectStorage request windows');
  if(!p.validRows) warnings.push('No usable title-present interval windows');
  if(m.rows!==m.validBudgetRows || d.rows!==d.validRows || p.rows!==p.validRows) warnings.push('Malformed, repeated, reversed or unavailable records excluded');
  if(!ordered) warnings.push('Timestamp order reversed; coverage unknown');
  if(reportedDroppedLogEvents) warnings.push('Async logging reported dropped events; coverage incomplete, affected subsystems unknown');
  const logEnd=lastLineTimed?end:null;
  const memory={...m,...coverage(mc,logEnd,ordered)}, storage={...d,...coverage(dc,logEnd,ordered)};
  const titlePresentIntervals={...p,...coverage(pc,logEnd,ordered),
    measurement:'Reported title present-loop intervals. The boundary differs by path (direct DXGI entry versus after explicit frame-generation presentation work). Not GPU completion, rendered FPS, generated FPS, physical scanout or input latency. Only logged windows; tails are rounded window values, not pooled percentiles or complete run coverage.'};
  for(const [label,s] of [['memory',memory],['storage',storage],['title present intervals',titlePresentIntervals]]) {
    if((s.secondsSinceLastAtLogEnd??0)>30 || (s.maxObservedGapSec??0)>30) warnings.push(label+': sample gap or tail over 30 s; not continuous coverage');
  }
  return {schema:'rebirth.log.v1',fps:null,reportedDroppedLogEvents,memory,storage,titlePresentIntervals,warnings};
}
const usage='node tools/rebirth/perf.mjs log RUN.log | frames BASE.csv META.json | compare A.csv A.json B.csv B.json [--out NEW.json]';
function cli(args) {
  if(!args.length || args[0]==='--help') {console.log(usage);return;}
  let out;
  if(args.length>=3 && args.at(-2)==='--out'){out=args.pop();args.pop();localPath(out);}
  let result;
  if(args[0]==='log' && args.length===2) result=runtime(read(args[1]));
  else if(args[0]==='frames' && args.length===3) {
    const meta=JSON.parse(read(args[2],8192)); metadata(meta);
    result={schema:'rebirth.frames.v1',build:meta.build,...frames(read(args[1]))};
  }
  else if(args[0]==='compare' && args.length===5) result=compare(read(args[1]),JSON.parse(read(args[2],8192)),read(args[3]),JSON.parse(read(args[4],8192)));
  else throw Error(usage);
  const json=JSON.stringify(result,null,2)+'\n';
  if(out!==undefined) fs.writeFileSync(out,json,{flag:'wx',mode:0o600}); else process.stdout.write(json);
}
if(process.argv[1] && path.resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
  try {cli(process.argv.slice(2));} catch(e) {console.error('Audit refused: '+e.message);process.exitCode=1;}
}
