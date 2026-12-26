import assert from 'node:assert/strict'
import test from 'node:test'
import { Script } from 'node:vm'
import { setImmediate as tick } from 'node:timers/promises'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'
import { pathFields } from '../src/controls.ts'

const names = ['changePath', 'savePath', 'selectStateRoot', 'pickPath', 'renderPathSettingRow', 'pathIndicator']
const script = new Script(launcherScript(statements.filter(node => ts.isFunctionDeclaration(node) &&
  names.includes(node.name?.text)).map(node => node.getText()).join('\n')), { filename: 'launcher:state-root' })

function fixture() {
  const initial = { gameDir: 'C:/Game', larpExe: 'C:/Rebirth/install/vodka.exe',
    dataDir: 'C:/Rebirth/data', cacheDir: 'C:/Rebirth/cache', bindings: 'C:/Rebirth/data/bindings.ini',
    shaderReplace: '', modsDir: '' }
  const calls = [], modal = [], events = []
  const inputs = Object.fromEntries(Object.entries(initial).map(([key, value]) => ['path-' + key, { value, title: value }]))
  const s = {
    boot: { platform: { defaultDataDir: 'C:/Rebirth/data', defaultCacheDir: 'C:/Rebirth/cache', pickers: [] } },
    config: { paths: { ...initial }, activeProfile: 'Default' },
    updateRevision: 0, configQueue: Promise.resolve(), tab: 'Settings', settingsTab: 'launcher',
    settingsRequest: 3, bindingsRevision: 6, saveSourcesRequest: 10, pathFields,
    pathStates: Object.fromEntries(Object.keys(initial).map(key => [key, { state: 'ok', detail: 'Ready' }])),
    el: id => inputs[id], t: (text, arg) => text.replace('{0}', arg ?? '{0}'), tx: String, esc: String, backendText: String, icons: {},
    setNotice(message, error) { s.notice = [String(message), error] },
    refreshReady: async () => events.push('ready'), refreshSettings: async () => events.push('settings'),
    refreshBindings: async () => events.push('bindings'), refreshDisplays: async () => events.push('displays'),
    refreshSaveSources: async () => events.push('saves'), drawSettingsTabContent() {},
    renderPane() {}, updateChrome() {}, clearTrimUndo() {},
    async saveConfig() { calls.push(['save_config']); throw Error('state folder cannot use generic save') },
    async flushPendingWrites() { events.push('flush'); await s.flush; },
    async confirmAction(heading, body, action) { modal.push({ heading, body, action }); return await s.consent },
    async invoke(command, args) {
      calls.push([command, JSON.parse(JSON.stringify(args))])
      if (command !== 'select_state_root') return
      if (s.failure) throw Error(s.failure)
      await s.write
      return { ...s.config.paths, [args.kind + 'Dir']: s.canonical ?? args.path, ...(args.kind === 'data' ? { bindings: '' } : {}) }
    },
    open: async () => s.picked,
    consent: true,
  }
  script.runInNewContext(s)
  return Object.assign(s, { initial, calls, modal, events, inputs })
}

test('alternate data folder requires explicit consent then dedicated transaction, flushes old writes and adopts authoritative paths', async () => {
  const s = fixture(), gate = Promise.withResolvers()
  s.flush = gate.promise
  s.canonical = 'D:/CanonicalData'
  const change = s.changePath('dataDir', 'D:/Data')
  await tick()
  assert.equal(s.modal.length, 1, 'explicit confirmation')
  assert.match(s.modal[0].body, /C:\/Rebirth\/data/)
  assert.match(s.modal[0].body, /D:\/Data/)
  assert.equal(s.config.paths.dataDir, s.initial.dataDir)
  assert.deepEqual(s.calls, [], 'no native transaction before flush')
  gate.resolve()
  assert.equal(await change, true)
  assert.deepEqual(s.calls, [['select_state_root', { kind: 'data', path: 'D:/Data', expectedPath: s.initial.dataDir, confirmed: true }]])
  assert.equal(s.config.paths.dataDir, 'D:/CanonicalData')
  assert.equal(s.config.paths.bindings, '')
  assert.equal(s.config.paths.cacheDir, s.initial.cacheDir)
  assert.equal(s.inputs['path-dataDir'].value, 'D:/CanonicalData')
  assert.ok(s.events.includes('settings') && s.events.includes('bindings') && s.events.includes('ready'))
  assert.equal(s.editingProfile, false)
})

test('cancel, stale consent, failed pending write, native refusal and busy process leave the active path untouched', async () => {
  for (const reason of ['cancel', 'stale', 'flush', 'native', 'busy']) {
    const s = fixture(), response = Promise.withResolvers()
    if (reason === 'cancel') s.consent = false
    if (reason === 'stale') s.consent = response.promise
    if (reason === 'flush') s.flush = Promise.reject(Error('save failed'))
    if (reason === 'native') s.failure = 'folder not accepted'
    if (reason === 'busy') s.process = { active: true, kind: 'shaders' }
    const choice = s.changePath('cacheDir', 'D:/Cache')
    if (reason === 'stale') {
      await tick()
      s.updateRevision++
      response.resolve(true)
    }
    assert.equal(await choice, false, reason)
    assert.equal(s.config.paths.cacheDir, s.initial.cacheDir, reason)
    assert.equal(s.inputs['path-cacheDir'].value, s.initial.cacheDir, reason)
    assert.equal(s.calls.filter(([command]) => command === 'select_state_root').length, reason === 'native' ? 1 : 0, reason)
    assert.ok(!s.calls.some(([command]) => command === 'save_config'), reason)
    assert.ok(!s.editingProfile, reason)
  }
})

test('native picker and explicit default recovery use the same transaction, cache switch does not reload data settings', async () => {
  const s = fixture()
  s.picked = 'E:/Cache'
  assert.equal(await s.pickPath('cacheDir'), true)
  assert.equal(s.config.paths.cacheDir, 'E:/Cache')
  assert.match(s.renderPathSettingRow('cacheDir'), /data-clear-path="cacheDir"/)
  assert.doesNotMatch(s.renderPathSettingRow('dataDir'), /data-clear-path="dataDir"/)
  assert.equal(await s.changePath('cacheDir', ''), true)
  assert.equal(s.config.paths.cacheDir, s.initial.cacheDir)
  assert.deepEqual(s.calls, [
    ['select_state_root', { kind: 'cache', path: 'E:/Cache', expectedPath: s.initial.cacheDir, confirmed: true }],
    ['select_state_root', { kind: 'cache', path: s.initial.cacheDir, expectedPath: 'E:/Cache', confirmed: true }],
  ])
  assert.ok(!s.events.includes('settings') && !s.events.includes('bindings'))
})

test('queued unrelated config writes cannot restore bindings from before an authoritative data-root switch', async () => {
  const node = statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'saveConfig')
  const queue = Promise.withResolvers(), writes = []
  const s = {
    config: { activeProfile: 'Profile 1', launch: {}, paths: {
      dataDir: 'C:/Rebirth/data', cacheDir: 'C:/Rebirth/cache', bindings: 'C:/Rebirth/data/bindings.ini',
      gameDir: 'C:/Game', larpExe: 'C:/Rebirth/install/vodka.exe', shaderReplace: '', modsDir: '',
    } },
    configQueue: queue.promise, savingCount: 0, structuredClone,
    updateSyncPill() {}, reportSaveFailure(error) { throw error },
    async invoke(command, args) { assert.equal(command, 'save_config'); writes.push(args.config.paths) },
  }
  new Script(launcherScript(node.getText())).runInNewContext(s)
  const write = s.saveConfig()
  // The dedicated IPC returns authoritative Paths while the older config
  // snapshot is queued, including the reset of the old bindings override.
  s.config.paths = { ...s.config.paths, dataDir: 'D:/Data', bindings: '' }
  queue.resolve()
  await write
  assert.equal(writes[0].dataDir, 'D:/Data')
  assert.equal(writes[0].bindings, '')
})
