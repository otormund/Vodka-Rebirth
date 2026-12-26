import test from 'node:test'
import assert from 'node:assert/strict'
import { runHealthFrontend } from '../src/update-health.ts'

const marker = { protocol: 1, proof: '00112233445566778899aabbccddeeff' }
function fixture() {
  const calls = []
  const app = { tagName: 'DIV', setAttribute: (name, value) => calls.push(['attribute', name, value]) }
  const document = {
    title: 'Vodka Rebirth',
    readyState: 'interactive',
    querySelector(selector) {
      return ({
        '#app': app,
        '#boot-splash': { tagName: 'DIV' },
        'script[type="module"][src]': { src: 'http://tauri.localhost/assets/index-example.js' },
      })[selector] ?? null
    },
  }
  const deps = {
    document,
    locationHref: 'http://tauri.localhost/index.html',
    cssValue: name => ({ '--accent': '#ff5026', '--font-sans': 'Segoe UI' })[name] ?? '',
    invoke: async (...args) => { calls.push(['invoke', ...args]) },
  }
  return { calls, deps, document, app }
}

test('absent health marker does not access DOM or IPC and leaves regular branch untouched', async () => {
  const deps = new Proxy({}, {get(){ assert.fail('normal startup was touched') }})
  assert.equal(await runHealthFrontend(undefined, deps), false)
})

test('health proof requires app document plus real bundled module/style and only invokes one health command', async () => {
  const f = fixture()
  assert.equal(await runHealthFrontend(marker, f.deps), true)
  assert.deepEqual(f.calls, [
    ['attribute','data-rebirth-health','ready'],
    ['invoke','rebirth_health_ready', { protocol:1, proof:marker.proof }]
  ])
})

test('malformed marker can never fall through as normal startup or invoke IPC', async () => {
  for(const bad of [null, false, '', [], {}, {protocol:2,proof:marker.proof},
      {protocol:1,proof:'0'.repeat(32)}, {protocol:1,proof:'A'.repeat(32)}, {...marker, command:'play'}]) {
    const f=fixture()
    await assert.rejects(runHealthFrontend(bad, f.deps), /health/i)
    assert.deepEqual(f.calls,[])
  }
})

test('wrong origin, development URL, missing HTML or unloaded CSS cannot send readiness', async () => {
  for(const mutation of [
    f=>f.deps.locationHref='http://127.0.0.1:1420/',
    f=>f.deps.locationHref='http://tauri.localhost/index.html?override=1',
    f=>f.document.title='Unexpected',
    f=>f.document.readyState='loading',
    f=>f.document.querySelector=()=>null,
    f=>f.deps.cssValue=()=>'',
    f=>{const old=f.document.querySelector; f.document.querySelector=s=>s.startsWith('script')?{src:'http://tauri.localhost/src/main.ts'}:old(s)},
    f=>{const old=f.document.querySelector; f.document.querySelector=s=>s.startsWith('script')?{src:'https://foreign.example/assets/index.js'}:old(s)}
  ]) {
    const f=fixture()
    mutation(f)
    await assert.rejects(runHealthFrontend(marker, f.deps), /health/i)
    assert.deepEqual(f.calls,[])
  }
})

test('native rejection propagates with no fallback or another IPC request', async () => {
  const f = fixture()
  f.deps.invoke = async (...args)=>{ f.calls.push(['invoke', ...args]); throw Error('health refused') }
  await assert.rejects(runHealthFrontend(marker,f.deps), /health refused/)
  assert.equal(f.calls.filter(c=>c[0]==='invoke').length,1)
})

test('hidden/symbol marker fields do not broaden the exact proof object', async () => {
  for(const bad of [Object.defineProperty({...marker}, 'hidden', { value: true }), {...marker, [Symbol('extra')]:true}]) {
    const f=fixture()
    await assert.rejects(runHealthFrontend(bad, f.deps), /health/i)
    assert.deepEqual(f.calls,[])
  }
})
