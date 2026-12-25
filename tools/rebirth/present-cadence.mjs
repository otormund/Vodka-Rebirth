// Standalone reader for the internal-runner CPU present-call trace.
// Neither a base-rendered-frame trace nor measurement of actual scanout.
// Never pass these rows to perf.mjs frames/compare.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const MAX_BYTES=4*1024*1024, MAX_ROWS=65536, CAPTURE_US=60000000;
const MIN_INTERVALS=100, EDGE_TOLERANCE_US=1500000;
const round=n=>Math.round(n*1000)/1000;
function requireThat(ok,why){if(!ok) throw Error(why);}
function uint(s){
  requireThat(/^\d+$/.test(s),'Invalid integer');
  const n=Number(s);
  requireThat(Number.isSafeInteger(n),'Unsafe integer');
  return n;
}

export function presentCadence(text){
  requireThat(typeof text==='string' && Buffer.byteLength(text)<=MAX_BYTES && text.endsWith('\n') && !text.includes('\0'),
    'Expected bounded finished UTF-8 CSV, including its final newline');
  const lines=text.slice(0,-1).split(/\r?\n/);
  // Rust writes LF; accept unmodified CRLF conversions too.
  lines[lines.length-1]=lines[lines.length-1].replace(/\r$/,'');
  requireThat(lines.length>=MIN_INTERVALS+4 && lines.length<=MAX_ROWS+3 && lines.every(l=>l.length<=512),
    'Insufficient/excessive rows or invalid line length');
  const [source,header,...body]=lines;
  const provenance=/^# rebirth-present-call-cadence-v1; not GPU completion; utc_anchor_ms=(\d+)$/.exec(source);
  requireThat(provenance && uint(provenance[1])>0,'Wrong cadence source or missing UTC anchor');
  requireThat(header==='title_present_id,call_entry_us,presentation_epoch','Wrong cadence header');
  const footer=/^# end=elapsed; rows=(\d+); missing_ids=0; rejected=0; dropped=0; excluded_edges=0; pending_tail=0$/.exec(body.pop());
  requireThat(footer && uint(footer[1])===body.length,'Incomplete cadence capture, dropped/rejected/missing samples, or footer row count mismatch');
  let first, previousUs, previousId, epoch, hitches=0;
  const sorted=[];
  for(const row of body){
    const m=/^(\d+),(\d+),(\d+)$/.exec(row);
    requireThat(m,'Malformed present-call row');
    const [id,t,e]=m.slice(1).map(uint);
    requireThat(id>0 && e>0 && t<CAPTURE_US,'Invalid present ID/epoch or time outside capture window');
    if(previousId===undefined){first=t;epoch=e;}
    else {
      requireThat(epoch===e,'Swap-chain creation/resize changed presentation epoch');
      requireThat(id===previousId+1 && t>previousUs,'Repeated, missing, or unordered title present ID/entry timestamp');
      const dt=t-previousUs;
      sorted.push(dt);
      if(dt>=65000) hitches++;
    }
    previousUs=t; previousId=id;
  }
  const spanUs=previousUs-first, n=sorted.length;
  requireThat(n>=MIN_INTERVALS && first<=EDGE_TOLERANCE_US &&
    previousUs>=CAPTURE_US-EDGE_TOLERANCE_US && spanUs>=CAPTURE_US-2*EDGE_TOLERANCE_US,
    'Insufficient complete-window coverage: at least 100 intervals, both endpoints within 1.5 s of capture edges');
  sorted.sort((a,b)=>a-b);
  const mid=Math.floor(n/2);
  const median=n%2 ? sorted[mid] : (sorted[mid-1]+sorted[mid])/2;
  return {
    schema:'rebirth.present-call-cadence.v1',
    measurement:'CPU entry timestamps of consecutive successful direct DXGI Present calls (observed FG off)',
    captureUtcAnchorMs:uint(provenance[1]),
    presentationEpoch:epoch,
    capturedRows:body.length,
    intervalCount:n,
    firstCallEntryMs:first/1000,
    lastCallEntryMs:previousUs/1000,
    observedSpanMs:spanUs/1000,
    meanSuccessfulDirectPresentCallsPerSecond:round(n*1000000/spanUs),
    medianCallEntryIntervalMs:round(median/1000),
    p95CallEntryIntervalMs:sorted[Math.ceil(.95*n)-1]/1000,
    p99CallEntryIntervalMs:sorted[Math.ceil(.99*n)-1]/1000,
    maxCallEntryIntervalMs:sorted[n-1]/1000,
    intervalsAtLeast65ms:hitches,
    intervalsAtLeast65msPerMinute:round(hitches*60000000/spanUs),
    renderedFrameFps:null,
    physicalScanoutFps:null,
    interpretation:'Application present-call cadence only, not GPU frame completion, unique rendered content, physical scanout, or GPU frame time. The reader cannot prove the route, settings, FG state between calls or absence of loading. Compare independently repeated equally instrumented runs only.'
  };
}

const usage='node tools/rebirth/present-cadence.mjs FINISHED_PRIVATE_CADENCE.csv';
function readLocal(file){
  requireThat(typeof file==='string' && file.length>0 && !/^[\\/]{2}/.test(file) &&
    !file.replace(/^[A-Za-z]:/,'').includes(':'),'Specify a local regular file, not a device, share, or stream');
  requireThat(fs.lstatSync(file).isFile(),'Expected a regular local file');
  const fd=fs.openSync(file,'r');
  try {
    const before=fs.fstatSync(fd);
    requireThat(before.isFile() && before.size<=MAX_BYTES,'Capture file is not regular or exceeds 4 MiB');
    const buffer=Buffer.alloc(before.size);
    let used=0;
    while(used<buffer.length){
      const got=fs.readSync(fd,buffer,used,buffer.length-used,null);
      if(!got) break;
      used+=got;
    }
    const after=fs.fstatSync(fd);
    requireThat(used===before.size && after.size===before.size && after.mtimeMs===before.mtimeMs,
      'Capture changed while reading; wait for writer to finish');
    return new TextDecoder('utf-8',{fatal:true}).decode(buffer);
  } finally { fs.closeSync(fd); }
}
if(process.argv[1] && path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  try {
    const [file,...rest]=process.argv.slice(2);
    if(file==='--help' && !rest.length){console.log(usage);}
    else{
      requireThat(file && !rest.length,usage);
      console.log(JSON.stringify(presentCadence(readLocal(file)),null,2));
    }
  }catch(e){console.error(e.message);process.exitCode=1;}
}
