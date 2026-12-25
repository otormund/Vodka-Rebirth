// Optional Windows/NVIDIA diagnostic, independent of the game process.
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {performance} from 'node:perf_hooks';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {setTimeout as sleep} from 'node:timers/promises';

const run=promisify(execFile);
const usage='node tools/rebirth/gpu.mjs ADAPTER_INDEX SAMPLES [--out NEW.json] (1..120 samples, once per second)';
function check(ok,msg){ if(!ok) throw Error(msg); }
export function parseGpu(line,index){
  const fields=line.trim().split(',').map(v=>v.trim());
  check(fields.length===4 && fields.every(v=>/^\d+$/.test(v)), 'Unsupported or missing NVIDIA counter');
  const [adapter,utilizationPct,usedMiB,totalMiB]=fields.map(Number);
  check(fields.every(v=>Number.isSafeInteger(Number(v))) && adapter===index && utilizationPct<=100 && totalMiB>0 && usedMiB<=totalMiB,'Unexpected adapter or counters');
  return {utilizationPct,usedMiB,totalMiB};
}
export async function collectGpu(index,count,io) {
  check(Number.isInteger(index)&&index>=0&&index<=31&&Number.isInteger(count)&&count>=1&&count<=120,usage);
  const start=io.time(),samples=[];
  for(let slot=0;slot<count;) {
    const wait=start+slot*1000-io.time(); if(wait>0) await io.sleep(wait);
    // Suspension can wake the process long after its last planned deadline.
    const due=Math.max(slot,Math.floor((io.time()-start)/1000));
    if(due>=count) break;
    let data;
    try { data=parseGpu(await io.query(index),index); }
    catch {data={utilizationPct:null,usedMiB:null,totalMiB:null};}
    const t=io.time()-start;
    samples.push({slot:due,tMs:Math.round(t),...data});
    slot=Math.max(due+1,Math.ceil(t/1000));
  }
  const valid=samples.filter(s=>s.usedMiB!=null), utils=valid.map(s=>s.utilizationPct).sort((a,b)=>a-b);
  const n=valid.length;
  return {schema:'rebirth.nvidia.v1',adapterIndex:index,scope:'whole-adapter; not per-process, not DXGI budget', expected:count,
    attempted:samples.length,valid:n,skipped:count-samples.length,
    elapsedMs:Math.round(io.time()-start),maxValidGapMs:n>=2?Math.max(...valid.slice(1).map((s,i)=>s.tMs-valid[i].tMs)):null,
    medianUtilizationPct:n?((utils[Math.floor((n-1)/2)]+utils[Math.floor(n/2)])/2):null,
    peakUsedMiB:n?Math.max(...valid.map(s=>s.usedMiB)):null,samples};
}
async function cli(args) {
  if(args.length===1 && args[0]==='--help'){console.log(usage);return;}
  check(args.length===2 || (args.length===4 && args[2]==='--out'),usage);
  const [adapter,count,,out]=args;
  check(/^\d+$/.test(adapter)&&/^\d+$/.test(count),usage);
  if(out!==undefined) check(/\.json$/i.test(out) && !/^[\\/]{2}/.test(out) && !fs.existsSync(out),'Choose a new local .json file');
  check(process.platform==='win32','This optional collector requires Windows and the NVIDIA driver CLI');
  const exe=path.join(process.env.SystemRoot||'C:\\Windows','System32','nvidia-smi.exe');
  check(fs.existsSync(exe),'Driver-provided System32 nvidia-smi.exe not found');
  const report=await collectGpu(Number(adapter),Number(count),{time:()=>performance.now(),sleep,query:async id=>
    (await run(exe,['-i',String(id),'--query-gpu=index,utilization.gpu,memory.used,memory.total','--format=csv,noheader,nounits'],
      {timeout:2500,maxBuffer:4096,windowsHide:true})).stdout});
  const json=JSON.stringify(report,null,2)+'\n';
  if(out!==undefined) fs.writeFileSync(out,json,{flag:'wx',mode:0o600}); else process.stdout.write(json);
  if(!report.valid) process.exitCode=2;
}
if(process.argv[1] && path.resolve(process.argv[1])===fileURLToPath(import.meta.url))
  cli(process.argv.slice(2)).catch(e=>{console.error('GPU capture refused: '+e.message);process.exitCode=1;});
