import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { resolutionChoices, resolutionGroups } from '../src/controls.ts'
import { launcherScript, modules } from './launcher-source.mjs'

function load(file, bindings, result) {
  const source = modules.find(module => module.fileName === file).statements
    .filter(node => !ts.isImportDeclaration(node))
    .map(node => node.getText().replace(/^export /, '')).join('\n')
  return runInNewContext(launcherScript(source + '\n;' + result), bindings)
}

function fixture(overrides = {}) {
  const calls = []
  const idle = { active: false, cacheReady: false, downloading: false, virageInstalled: false, virageVersion: '1.0.0', runs: [] }
  const options = modules.find(module => module.fileName === 'render.ts').statements
    .find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'resolutionOptions')
  const resolutionOptions = runInNewContext(launcherScript(options.getText() + '\n;resolutionOptions'), {
    definitions: new Map(), resolutionChoices, resolutionGroups, esc: String, formatChoiceLabel: String, ...overrides,
  })
  const api = load('pages/benchmark.ts', {
    resolutionOptions,
    esc: String, t: String, tx: String, formatChoiceLabel: String, getLanguage: () => 'en',
    isBusyProcess: () => false, shadersReady: () => true, icons: {}, virageIcon: '',
    config: { paths: { gameDir: 'game', larpExe: 'core', dataDir: 'data', cacheDir: 'cache' }, launch: { console: 'series-x' } },
    values: {}, confirmAction: async () => true,
    openBenchmarkRun: async id => calls.push(['open', id]),
    deleteBenchmarkRun: async id => calls.push(['delete', id]),
    benchmarkHistory: async () => idle, updateChrome() {}, definitions: new Map(),
    flushPendingWrites: async () => calls.push('flush'), startBenchmark: async () => calls.push('start'),
    importBenchmarkPackage: async () => { calls.push('import'); return true },
    ...overrides,
  }, '({ page, renderBenchmark, renderDetail, manageRun, refresh, onClick, importLocal: typeof importLocal === \"function\" ? importLocal : undefined })')
  api.page.history = { ...idle }; api.page.overviewKnown = true
  return { ...api, calls }
}

test('Benchmark variants show all output groups and keep the selected size', () => {
  const { page, renderBenchmark } = fixture({ hardware: { displayWidth: 5120, displayHeight: 1440 } })
  page.variants.push({ resolution: '2160x1440', profile: 'current', upscaler: 'current', upscalerMode: 'current', textureDetail: 'current' })
  const select = renderBenchmark().match(/data-bench-field="resolution"[^>]*>([\s\S]*?)<\/select>/)[1]
  assert.equal(select.match(/<optgroup/g).length, 6)
  assert.equal(select.match(/<option /g).length, 25)
  assert.match(select, /value="current">Current<\/option><optgroup label="32:9">/)
  assert.match(select, /value="2160x1440" selected/)
})

test('Benchmark advertises only explicit local package import, not automatic download or execution', () => {
  const { page, renderBenchmark } = fixture()
  assert.match(renderBenchmark(), /data-bench-import/)
  assert.match(renderBenchmark(), /No verified VIrage package/)
  assert.match(renderBenchmark(), /data-bench-start disabled/)
  assert.match(renderBenchmark(), /Benchmark execution is not available yet/)
  assert.doesNotMatch(renderBenchmark(), /First run downloads|Downloading VIrage|GTA Hub/)
  Object.assign(page.history, { virageInstalled: true, cacheReady: true })
  assert.match(renderBenchmark(), /VIrage package verified/)
  assert.match(renderBenchmark(), /data-bench-start disabled/)
  page.overviewKnown = false
  assert.doesNotMatch(renderBenchmark(), /VIrage package verified/)
})

test('Cache availability and profile hints never unlock execution before the isolated controller', async () => {
  const { page, renderBenchmark, refresh } = fixture({
    shadersReady: () => false,
    benchmarkHistory: async cacheDir => ({ active: false, cacheReady: cacheDir === 'cache', virageInstalled: true, runs: [] }),
  })
  assert.match(renderBenchmark(), /data-bench-start disabled/)
  await refresh()
  assert.match(renderBenchmark(), /data-bench-start disabled/)
  assert.match(renderBenchmark(), /Frame generation is always off/)
  const variant = { profile: 'series-x', resolution: 'current', upscaler: 'current', upscalerMode: 'current', textureDetail: 'current' }
  page.variants.push(variant)
  assert.doesNotMatch(renderBenchmark(), /different console profile/)
  variant.profile = 'series-s'
  assert.match(renderBenchmark(), /different console profile/)
  assert.match(renderBenchmark(), /data-bench-start disabled/)
})

test('The stale Start button cannot call the legacy runner; local import is explicit and refreshes verified status', async () => {
  let verified = false
  const f = fixture({ benchmarkHistory: async()=>({ active:false, cacheReady:false, virageInstalled:verified, virageVersion:'1.0.0',runs:[] }) })
  f.onClick({target:{closest:()=>({disabled:false,dataset:{benchStart:''}})}})
  await new Promise(resolve=>setImmediate(resolve))
  assert.deepEqual(f.calls,[])
  assert.equal(typeof f.importLocal,'function')
  verified=true
  await f.importLocal()
  assert.deepEqual(f.calls,['import'])
  assert.equal(f.page.history.virageInstalled,true)
  assert.match(f.renderBenchmark(),/VIrage package verified/)
  assert.match(f.renderBenchmark(),/data-bench-start disabled/)
})

test('Import cancellation, failure and active-game denial cannot produce a verified package', async () => {
  let calls = 0
  const cancel=fixture({importBenchmarkPackage:async()=>{calls++;return false}})
  assert.equal(typeof cancel.importLocal,'function')
  await cancel.importLocal()
  assert.equal(calls,1)
  assert.equal(cancel.page.history.virageInstalled,false)
  assert.equal(cancel.page.error,'')
  const failed=fixture({importBenchmarkPackage:async()=>{throw Error('SHA-256 mismatch')}, backendText:String})
  await failed.importLocal()
  assert.match(failed.page.error,/SHA-256 mismatch/)
  assert.equal(failed.page.importing,false)
  assert.doesNotMatch(failed.renderBenchmark(),/VIrage package verified/)
  const inGame=fixture({isBusyProcess:()=>true})
  assert.match(inGame.renderBenchmark(),/data-bench-import disabled/)
  await inGame.importLocal()
  assert.deepEqual(inGame.calls,[])
})

test('The only benchmark installation IPC is the no-argument local native ZIP picker; execution remains unregistered',()=>{
  const api=readFileSync(new URL('../src/api/benchmark.ts',import.meta.url),'utf8')
  const main=readFileSync(new URL('../src-tauri/src/main.rs',import.meta.url),'utf8')
  const foundation=readFileSync(new URL('../src-tauri/src/foundation.rs',import.meta.url),'utf8')
  const handlers=main.split('tauri::generate_handler![')[1].split('];')[0]
  assert.match(api,/invoke<boolean>\('import_benchmark_package', \{\}\)/)
  assert.doesNotMatch(api,/invoke[^\n]+\('start_benchmark'/)
  assert.match(handlers,/\bimport_benchmark_package,/)
  assert.doesNotMatch(handlers,/\bstart_benchmark,/)
  assert.match(main,/async fn import_benchmark_package[\s\S]*?blocking_pick_file\(\)[\s\S]*?change_local_install[\s\S]*?benchmark::import_local_package/)
  assert.match(foundation,/command\s*==\s*"import_benchmark_package"[\s\S]*?map\.is_empty\(\)/)
})
test('Details show pacing, open the selected folder and drop deleted runs from comparisons', async () => {
  const { page, renderDetail, manageRun, calls } = fixture()
  const run = { id: 'run-1', started: 1, passes: [], track: 'atlantic', variant: 0, settings: { vsync: 'on', frame_pacing: 'off' } }
  page.history.runs = [run]
  page.detail = run.id
  page.selected = [run.id, 'run-2']
  assert.match(renderDetail(run), /VSync<\/dt><dd>on/)
  assert.match(renderDetail(run), /Smooth frame pacing<\/dt><dd>off/)
  page.history.active = true
  assert.match(renderDetail(run), /data-bench-delete="run-1" disabled/)
  await manageRun(run.id, false)
  await manageRun(run.id, true)
  assert.deepEqual(calls, [['open', 'run-1']])
  page.history.active = false
  await manageRun(run.id, true)
  assert.deepEqual(calls.at(-1), ['delete', 'run-1'])
  assert.equal(page.detail, '')
  assert.deepEqual([...page.selected], ['run-2'])
  assert.equal(page.history.runs.length, 0)
})

test('PNG report uses its translated heading and finite chart coordinates for invalid frame times', async () => {
  const labels = []
  const ctx = new Proxy({
    fillText: label => labels.push(label),
    roundRect: (...args) => assert.ok(args.slice(0, 4).every(Number.isFinite)),
    measureText: () => ({ width: 10 }),
  }, { get: (target, key) => target[key] ?? (() => {}) })
  const canvas = { getContext: () => ctx, toBlob: done => done({}) }
  const { renderReport, fpsAt } = load('pages/benchmark/report.ts', {
    Image: class { async decode() {} }, virageIcon: '',
    Path2D: class { addPath() {} }, document: { createElement: () => canvas },
    getComputedStyle: () => ({ getPropertyValue: () => '' }),
  }, '({ renderReport, fpsAt })')
  for (const ms of [0, -1, Infinity, NaN, Number.MIN_VALUE]) assert.equal(fpsAt(ms), 0)
  assert.equal(fpsAt(20), 50)
  await renderReport([{ summary: { fps_mean: 60, frametime_p95_ms: 0, frametime_p99_ms: -1 } }], {
    title: 'Rapport', credit: 'Avec VIrage', track: 'Atlantic', name: () => 'A', number: String, settings: () => [],
    metrics: ['FPS', 'p95', 'p99'],
  })
  assert.ok(labels.includes('Rapport · Atlantic'))
  assert.ok(labels.some(label => label.startsWith('Avec VIrage')))
  assert.ok(labels.includes('Vodka Rebirth'))
  assert.ok(labels.some(label => label.startsWith('Vodka Rebirth ')))
  assert.ok(!labels.some(label => label.startsWith('VODKA')))
})
