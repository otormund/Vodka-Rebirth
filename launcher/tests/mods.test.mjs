import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { LAUNCHER_LANGUAGES, setLanguage, t } from '../src/i18n.ts'
import { frameGenProvider, launchHook, runtimePlan, vendor, warnNeuralRendering } from '../src/runtimePlan.ts'

registerHooks({
  resolve(specifier, context, next) {
    return next(/^(\.\/locales\/|\.\/(controls|ui|i18n)$)/.test(specifier) ? specifier + '.ts' : specifier, context)
  },
})
const { renderMods } = await import('../src/mods.ts')

function fixture() {
  return {
    folders: [{ path: 'mods', default: true }, { path: 'other', fromEnv: true }],
    mods: [
      { name: '<x>&.asi', enabled: true, path: 'mods/<x>&.asi', folder: 'mods', shadowed: true },
      { name: 'a.dll', enabled: true, path: 'other/a.dll', folder: 'other', conflict: true },
    ],
    warnings: ['<script>bad()</script>'],
    noMods: true,
    vise: { enabled: true, canToggle: false, pluginsDir: 'plugins', scriptsDir: 'scripts', watch: false,
      plugins: [{ name: 'vise-luau.asi', enabled: false }], scripts: [{ name: 'one.luau', enabled: true }] },
  }
}
const inputs = html => html.match(/<input[^>]*>/g) ?? []

test('Rebirth local management ignores legacy folders, remote links and absent VISE; execution remains off', () => {
  const list = fixture()
  list.vise = null
  list.noMods = false // an old or stale status cannot claim execution support
  list.nativeConsent = { available: false, approved: false, reviewRequired: false }
  list.updates = { [list.mods[0].path]: { repo: 'other/old', version: '1.0' } }
  const html = renderMods(list, 'other', false, false, { localOnly: true })
  assert.match(html, /Native mod loading is not available in this build/)
  assert.match(html, /&lt;x&gt;&amp;\.asi/)
  assert.match(html, /data-action="mods-open"[^>]*data-folder="default"/)
  assert.doesNotMatch(html, /data-action="mods-(browse|clear|link|check)"|other\/a\.dll|other\/old|one\.luau|data-folder="(?:plugins|scripts|extra)"/)
  const nativeSwitch = inputs(html).find(input => input.includes('Native mods'))
  assert.ok(nativeSwitch && nativeSwitch.includes('disabled') && !nativeSwitch.includes(' checked'))
})

test('Rebirth local native execution requires explicit reviewed consent status', () => {
  const list = fixture()
  list.mods[0].shadowed = false
  list.nativeConsent = { available: true, approved: false, reviewRequired: false }
  const render = () => renderMods(list, 'other', true, false, { localOnly: true })
  const toggle = () => inputs(render()).find(input => input.includes('Native mods'))
  assert.ok(toggle() && !toggle().includes('disabled') && !toggle().includes(' checked'))
  list.nativeConsent.approved = true
  assert.ok(toggle().includes(' checked'))
  list.nativeConsent.reviewRequired = true
  list.nativeConsent.approved = false
  assert.ok(!toggle().includes(' checked'))
  assert.match(render(), /data-action="mods-revoke-consent"/)
  assert.doesNotMatch(render(), /data-action="mods-(link|browse|check)"|data-folder="extra"/)
})

test('Native consent transient failure is not a claim of an unsupported build', () => {
  const list = fixture()
  const render = () => renderMods(list, '', true, false, { localOnly: true })
  const nativeInput = () => inputs(render()).find(input => input.includes('Native mods'))
  assert.match(render(), /Status unavailable/)
  assert.doesNotMatch(render(), /Native mod loading is not available in this build/)
  assert.ok(nativeInput().includes('disabled') && !nativeInput().includes(' checked'))
  list.nativeConsentError = 'An operation is in progress <retry>'
  assert.match(render(), /An operation is in progress &lt;retry&gt;/)
  assert.match(render(), /Refresh/)
  assert.doesNotMatch(render(), /Native mod loading is not available in this build|<retry>/)
  list.nativeConsentLoading = true
  assert.ok(render().includes(t('Checking…')))
  assert.ok(nativeInput().includes('disabled'))
  delete list.nativeConsentLoading
  delete list.nativeConsentError
  list.nativeConsent = { available: false, approved: false, reviewRequired: false }
  assert.match(render(), /Native mod loading is not available in this build/)
  assert.ok(nativeInput().includes('disabled'))
})

test('Native consent refresh reports busy read failure, retries once when idle, and never mutates mods', async () => {
  const { runInNewContext } = await import('node:vm')
  const { launcherScript, statements } = await import('./launcher-source.mjs')
  const handler = statements.find(node => node.name?.text === 'refreshMods' &&
    node.getSourceFile().fileName === 'pages/mods.ts')
  const calls = [], timers = [], notices = []
  let busy = true, fail = true
  const app = {
    modsRequest: 0, tab: 'Mods', config: { paths: { larpExe: 'install/vodka.exe', modsDir: '' } },
    mods: { ...fixture(), nativeConsent: { available: true, approved: true, reviewRequired: false } },
    t, modsLocked: () => busy, setNotice: error => notices.push(error), renderPane() {},
    setTimeout(callback) { timers.push(callback); return timers.length },
    async invoke(command) {
      calls.push(command)
      if (command === 'list_mods') return fixture()
      if (command === 'list_mod_profiles') return { active: 'Default', saved: [], pending: false }
      assert.equal(command, 'native_mod_status')
      if (fail) throw 'An operation is in progress'
      return { available: true, approved: true, reviewRequired: false }
    },
  }
  runInNewContext(launcherScript(handler.getText()), app)
  const pending = app.refreshMods()
  assert.equal(app.mods.nativeConsent, undefined, 'previous approval is not used while refreshing')
  assert.equal(app.mods.nativeConsentLoading, true)
  await pending
  assert.equal(app.mods.nativeConsent, undefined)
  assert.equal(app.mods.nativeConsentError, 'An operation is in progress')
  assert.equal(timers.length, 1)
  busy = false
  fail = false
  await timers.shift()()
  assert.equal(app.mods.nativeConsent.available, true)
  assert.equal(app.mods.nativeConsent.approved, true)
  assert.equal(app.mods.nativeConsentError, undefined)
  assert.equal(timers.length, 0)
  assert.ok(calls.every(command => ['list_mods', 'native_mod_status', 'list_mod_profiles'].includes(command)))
  assert.equal(calls.filter(command => command === 'native_mod_status').length, 2)
  const html = renderMods(app.mods, '', true, false, { localOnly: true })
  assert.match(html, /Approved native mods will be loaded on the next Play/)
  assert.ok(inputs(html).find(input => input.includes('Native mods')).includes(' checked'))

  fail = true
  await app.refreshMods()
  assert.equal(timers.length, 1)
  await timers.shift()()
  assert.equal(timers.length, 0, 'failed retry does not schedule a polling loop')
  assert.equal(app.mods.nativeConsent, undefined)
  busy = true
  await app.refreshMods()
  const statusCalls = calls.filter(command => command === 'native_mod_status').length
  await timers.shift()()
  assert.equal(calls.filter(command => command === 'native_mod_status').length, statusCalls, 'no retry while busy')
  busy = false
  fail = false
  await app.refreshMods()
  assert.equal(app.mods.nativeConsentError, undefined, 'manual Refresh recovers after a long operation')
  assert.equal(app.mods.nativeConsent.available, true)
  assert.equal(notices.length, 0)
})

test('Rebirth local VISE renders only advertised local plugins/scripts and respects native consent and locks', () => {
  const list = fixture()
  list.vise = { enabled: true, canToggle: true, pluginsDir: 'install/VISE/plugins', scriptsDir: 'install/VISE/scripts',
    watch: false, plugins: [{ name: 'vise-luau.asi', enabled: true, conflict: false },
      { name: 'bad<plug>.asi', enabled: false, conflict: true }],
    scripts: [{ name: 'one.luau', enabled: true, conflict: false }] }
  list.nativeConsent = { available: true, approved: false, reviewRequired: false }
  list.mods[0].shadowed = false
  list.mods[0].viaViceHook = true
  list.updates = { 'unused': { repo: 'outside/repo', version: '1' } }
  const html = renderMods(list, 'outside', true, false, { localOnly: true })
  assert.match(html, /data-folder="plugins"/)
  assert.match(html, /data-folder="scripts"/)
  assert.match(html, /bad&lt;plug&gt;\.asi/)
  assert.match(html, /Scripts require vise-luau\.asi\./)
  assert.match(html, /one\.luau<\/bdi><small>Inactive<\/small>/)
  assert.doesNotMatch(html, /VISE and repository downloads|outside\/repo|data-action="mods-(browse|link|check|clear)"|data-folder="extra"/)
  const switches = inputs(html)
  const keyed = Object.fromEntries(switches.map(input => [JSON.stringify(JSON.parse(decodeURIComponent(input.match(/data-mod="([^"]+)"/)[1]))), input]))
  assert.ok(keyed[JSON.stringify({ kind: 'vise' })].includes(' checked'))
  assert.ok(!keyed[JSON.stringify({ kind: 'vise' })].includes(' disabled'))
  assert.ok(keyed[JSON.stringify({ kind: 'plugin', name: 'bad<plug>.asi' })].includes(' disabled'))
  assert.ok(!keyed[JSON.stringify({ kind: 'script', name: 'one.luau' })].includes(' disabled'))
  assert.ok(inputs(renderMods(list, 'outside', true, true, { localOnly: true })).every(input => input.includes(' disabled')))
  list.nativeConsent.approved = true
  assert.match(renderMods(list, '', true, false, { localOnly: true }), /<small>ViceHook<\/small>/)
  assert.doesNotMatch(renderMods(list, '', true, false, { localOnly: true }), /one\.luau<\/bdi><small>Inactive<\/small>/)
  list.vise.plugins[0].enabled = false
  assert.match(renderMods(list, '', true, false, { localOnly: true }), /one\.luau<\/bdi><small>Inactive<\/small>/)
  list.vise.canToggle = false
  const blocked = inputs(renderMods(list, '', true, false, { localOnly: true }))
  for (const label of ['VISE', 'vise-luau.asi', 'one.luau']) {
    assert.match(blocked.find(input => input.includes('aria-label="' + label + '"')), / disabled/)
  }
})

test('Rebirth VISE selections require known local rows and send only fixed IPC fields', async () => {
  const { runInNewContext } = await import('node:vm')
  const { launcherScript, statements } = await import('./launcher-source.mjs')
  const handler = statements.find(node => node.name?.text === 'setMod' &&
    node.getSourceFile().fileName === 'pages/mods.ts')
  const calls = []
  const warnings = []
  const list = fixture()
  list.vise = { enabled: false, canToggle: true,
    plugins: [{ name: 'vise-luau.asi', enabled: false }, { name: 'conflict.asi', enabled: false, conflict: true }],
    scripts: [{ name: 'one.luau', enabled: true }] }
  const app = { mods: list, modsRequest: 1, config: { paths: { larpExe: 'install/vodka.exe' } },
    t, tx: t, esc: String, confirmAction: async (...args) => { warnings.push(args); return true },
    invoke: async (command, args) => { calls.push([command, { ...args }]) } }
  runInNewContext(launcherScript(handler.getText()), app)
  await app.setMod({ kind: 'vise' }, true)
  await app.setMod({ kind: 'plugin', name: 'vise-luau.asi' }, true)
  await app.setMod({ kind: 'script', name: 'one.luau' }, false)
  assert.deepEqual(calls, [
    ['toggle_vise', { enabled: true }],
    ['toggle_vise_item', { kind: 'plugin', name: 'vise-luau.asi', enabled: true }],
    ['toggle_vise_item', { kind: 'script', name: 'one.luau', enabled: false }],
  ])
  assert.equal(warnings.length, 2)
  assert.ok(warnings.every(args => args[1].includes('arbitrary code')))
  await app.setMod({ kind: 'plugin', name: '../outside.asi' }, true)
  await app.setMod({ kind: 'plugin', name: 'conflict.asi' }, true)
  await app.setMod({ kind: 'script', name: 'one.luau' }, true) // unchanged
  app.mods.vise.canToggle = false
  await app.setMod({ kind: 'plugin', name: 'vise-luau.asi' }, true)
  await app.setMod({ kind: 'vise' }, true)
  assert.equal(calls.length, 3)
  app.mods.vise.canToggle = true
  app.confirmAction = async () => false
  await app.setMod({ kind: 'vise' }, true)
  assert.equal(calls.length, 3)
  app.confirmAction = async () => { ++app.modsRequest; return true }
  await app.setMod({ kind: 'vise' }, true)
  assert.equal(calls.length, 3)
})

test('Rebirth Mods opens only known local VISE directories and blocks legacy actions', async () => {
  const { runInNewContext } = await import('node:vm')
  const { launcherScript, statements } = await import('./launcher-source.mjs')
  const handler = statements.find(node => node.name?.text === 'runModAction' &&
    node.getSourceFile().fileName === 'pages/mods.ts')
  const list = fixture()
  const calls = []
  const app = { mods: list, modsLocked: () => false, invoke: async (command, args) => calls.push([command, { ...args }]) }
  runInNewContext(launcherScript(handler.getText()), app)
  for (const kind of ['default', 'plugins', 'scripts', 'extra', 'C:/other']) {
    await app.runModAction('mods-open', { dataset: { folder: kind } })
  }
  await app.runModAction('mods-browse', { dataset: {} })
  await app.runModAction('mods-link', { dataset: { path: 'external' } })
  assert.deepEqual(calls, ['default', 'plugins', 'scripts'].map(kind => ['open_mods_folder', { kind }]))
  app.mods.vise = null
  await app.runModAction('mods-open', { dataset: { folder: 'plugins' } })
  assert.equal(calls.length, 3)
})

test('GitHub actions are separate from switches and only available on managed files', () => {
  const list = fixture()
  const path = list.mods[0].path
  const source = { repo: 'addons/test', version: '1.0' }
  const options = result => ({ checks: new Map([[path, { source, result }]]) })
  const update = options({ available: true, source, tag: '<v2>' })
  list.updates = { [path]: source }
  list.mods[0].shadowed = false
  const html = renderMods(list, '', false, false, update)
  assert.doesNotMatch(html, /data-action="mods-(install|update)"/)
  assert.match(html, /data-action="mods-check"/)
  assert.match(html, /addons\/test · 1.0/)
  assert.match(html, /Update available: &lt;v2&gt;/)
  assert.doesNotMatch(html, /<v2>/)
  assert.equal(html.match(/data-action="mods-link"/g).length, 1)
  assert.match(html, /data-path="mods\/&lt;x&gt;&amp;\.asi"/)
  for (const label of html.match(/<label\b.*?<\/label>/gs)) assert.doesNotMatch(label, /data-action="mods-/)
  const busy = renderMods(list, '', false, true, { ...update, progress: 'Checking…' })
  assert.match(busy, /role="status">Checking…/)
  for (const action of ['check', 'link']) {
    assert.match(busy, new RegExp('data-action="mods-' + action + '"[^>]*disabled'))
  }
  const failed = renderMods(list, '', false, false, options('<error>'))
  assert.match(failed, /Check failed · &lt;error&gt;/)
  assert.doesNotMatch(failed, /data-action="mods-update"/)
  const current = renderMods(list, '', false, false, options({ available: false }))
  assert.match(current, /Up to date/)
  assert.doesNotMatch(current, /data-action="mods-update"/)
  const unknown = renderMods(list, '', false, false, options({ available: null, tag: 'v2.0' }))
  assert.match(unknown, /Latest release: v2.0/)
  assert.doesNotMatch(unknown, /Update available|Up to date/)
  list.updates[path] = { ...source, version: '2.0' }
  assert.doesNotMatch(renderMods(list, '', false, false, update), /Update available|Up to date/)
})

test('blocked and unreachable repositories do not hide independent results in any locale', async () => {
  globalThis.document = { documentElement: {} }
  const list = fixture()
  const errors = ['Unavailable for legal reasons (HTTP 451).', 'Cannot reach the repository host.']
  const results = [...errors, { available: true, tag: 'v2' }, { available: null, tag: 'rolling' }]
  const checks = new Map()
  list.updates = {}
  list.mods = results.map((result, i) => {
    const path = 'mods/' + i + '.asi'
    const source = { repo: 'owner/mod' + i, version: '1.0' }
    list.updates[path] = source
    checks.set(path, { source, result })
    return { name: i + '.asi', path, folder: 'mods', enabled: true }
  })
  for (const [language] of LAUNCHER_LANGUAGES.slice(1)) {
    await setLanguage(language)
    const html = renderMods(list, '', false, false, { checks })
    assert.equal(html.match(/class="mod-failure"/g).length, 2)
    assert.match(html, /451/)
    for (const error of errors) {
      if (language !== 'en') assert.notEqual(t(error), error)
      assert.ok(html.includes(t(error)))
    }
    assert.ok(html.includes(t('Update available: {0}', 'v2')))
    assert.ok(html.includes(t('Latest release: {0}', 'rolling')))
    assert.doesNotMatch(html, /class="mod-current"|mods-install/)
  }
  await setLanguage('en')
})

test('manual checks isolate failures and discard late replies after refresh', async () => {
  const { runInNewContext } = await import('node:vm')
  const { launcherScript, statements } = await import('./launcher-source.mjs')
  const handler = statements.find(node => node.name?.text === 'checkUpdates' &&
    node.getSourceFile().fileName === 'pages/mods.ts')
  const sources = Object.fromEntries(['blocked', 'offline', 'new', 'unknown'].map(path =>
    [path, { repo: 'owner/' + path, version: '1' }]))
  const checks = new Map()
  const app = {
    mods: { updates: sources }, config: {}, checks, progress: '', modsRequest: 1, structuredClone, t,
    async invoke(command, { path }) {
      assert.equal(command, 'check_mod_update')
      if (path === 'blocked') throw 'Unavailable for legal reasons (HTTP 451).'
      if (path === 'offline') throw 'Cannot reach the repository host.'
      return { source: sources[path], tag: 'v2', available: path === 'new' ? true : null }
    },
  }
  runInNewContext(launcherScript(handler.getText()), app)
  await app.checkUpdates()
  assert.match(checks.get('blocked').result, /451/)
  assert.match(checks.get('offline').result, /Cannot reach/)
  assert.equal(checks.get('new').result.available, true)
  assert.equal(checks.get('unknown').result.available, null)
  const pending = app.checkUpdates()
  ++app.modsRequest
  await pending
  assert.equal(checks.size, 0)
})

test('Mods safely renders every language and keeps file actions tied to their original paths', async () => {
  globalThis.document = { documentElement: {} }
  for (const [language] of LAUNCHER_LANGUAGES.slice(1)) {
    await setLanguage(language)
    const html = renderMods(fixture(), 'other', false, false)
    assert.ok(html.includes(t('Native mods')))
    assert.ok(html.includes(t('Inactive')))
    assert.ok(html.includes(t('Live reload is off.')))
    assert.ok(html.includes('LARP_NO_MODS=1'))
    assert.doesNotMatch(html, /<x>|<script>/)
    assert.match(html, /&lt;x&gt;&amp;\.asi/)
    const switches = inputs(html)
    assert.equal(switches.length, 6)
    assert.deepEqual(switches.map(s => s.includes(' disabled')), [true, false, true, true, false, false])
    const key = switches[1].match(/data-mod="([^"]+)"/)[1]
    assert.deepEqual(JSON.parse(decodeURIComponent(key)), { kind: 'file', path: 'mods/<x>&.asi' })
  }
  await setLanguage('en')
})

test('the active headline excludes shadowed duplicates and conflicting native mods', () => {
  const list = fixture()
  list.noMods = false
  list.mods.push({ name: '<x>&.asi', enabled: true, path: 'other/<x>&.asi', folder: 'other' })
  const html = renderMods(list, 'other', false, false)
  assert.match(html, /<h1[^>]*>Mod profiles<\/h1>/)
  assert.match(html, /1 of 3 mods are on/)
  assert.match(html, /Duplicate name/)
})

test('busy state prevents changes but leaves browsing and refresh available', () => {
  const list = fixture()
  const html = renderMods(list, 'other', false, true)
  assert.ok(inputs(html).every(input => input.includes(' disabled')))
  for (const kind of ['default', 'extra', 'plugins', 'scripts']) assert.ok(html.includes('id="mods-open-' + kind + '"'))
  assert.match(html, /data-action="mods-clear" disabled/)
  assert.match(html, /data-action="mods-browse" disabled/)
  assert.match(html, /data-action="mods-refresh">/)
  assert.match(renderMods({ ...list, vise: null, mods: [] }, '', false, false), /No native mods found/)
})

test('mod profile buttons escape names, highlight one selection and respect locks', () => {
  const profiles = { active: 'Free "Roam" <x>', saved: ['Default', 'Patrol'], pending: false }
  const html = renderMods({ ...fixture(), profiles }, '', false, false)
  assert.equal((html.match(/aria-pressed="true"/g) ?? []).length, 1)
  assert.ok(html.indexOf('>Default<') < html.indexOf('>Patrol<'))
  assert.match(html, /data-name="Free &quot;Roam&quot; &lt;x&gt;"/)
  assert.doesNotMatch(html, /<x>/)
  assert.match(html, /data-action="mods-rename"/)
  assert.match(html, /data-action="mods-delete"/)
  const buttons = renderMods({ ...fixture(), profiles }, '', false, true)
    .match(/<button[^>]*data-action="mods-(?:select|new|rename|delete)"[^>]*>/g)
  assert.equal(buttons.length, 6)
  assert.ok(buttons.every(b => b.includes('disabled')))
  const empty = renderMods({ ...fixture(), mods: [] }, '', false, false)
  assert.doesNotMatch(empty, /mods-delete|mods-rename/)
})

const packages = ['agility', 'sdl', 'dlss', 'dlss-int8', 'dlss-rr', 'dlss-latewarp', 'streamline', 'mfg', 'fsr', 'xess']
  .map(id => ({ id, status: 'Verified' }))
const settings = { upscaler: 'default', generator: 'default', generation: 'off', int8: false, rr: 'off', unlocker: false, frameWarp: 'off' }
test('only recommend packages needed by the selected GPU and features', () => {
  const plan = (vendorId, overrides, arch) => runtimePlan(packages, { vendorId, arch }, { ...settings, ...overrides }).recommended.map(p => p.id)
  assert.deepEqual(plan(0x1002), ['agility', 'sdl', 'fsr'])
  // Explicit unavailable SR does not become Auto/FSR; FG remains independent.
  for (const vendorId of [0x1002, 0x8086]) {
    assert.deepEqual(plan(vendorId, { upscaler: 'dlss' }), ['agility', 'sdl'])
    assert.deepEqual(plan(vendorId, { upscaler: 'fsr' }), ['agility', 'sdl', 'fsr'])
  }
  assert.deepEqual(plan(0x1002, { upscaler: 'dlss', generator: 'dlss', generation: '2x', unlocker: true, frameWarp: 'on' }), ['agility', 'sdl', 'fsr'])
  assert.deepEqual(plan(0x8086, { upscaler: 'xess' }), ['agility', 'sdl', 'xess'])
  assert.deepEqual(plan(0x10de, { upscaler: 'off' }), ['agility', 'sdl'])
  assert.deepEqual(plan(0x10de, { rr: 'on', int8: true, frameWarp: 'on', generation: '3x', unlocker: true }, 'ada'),
    ['agility', 'sdl', 'dlss', 'dlss-rr', 'streamline'])
  assert.equal(vendor({ vendorId: 0x1002, gpu: 'NVIDIA' }), 'amd')
  assert.equal(vendor({ gpu: 'Intel Arc' }), 'intel')
  assert.equal(vendor(), 'unknown')
})
test('DLSS providers and openNR warnings track the selected generation path, including Auto', () => {
  for (const [arch, int8, two, multi] of [
    ['ada', false, 'native', 'unlocker'], ['rtx40', true, 'native', 'unlocker'],
    ['blackwell', false, 'native', 'native'], ['rtx50', true, 'native', 'native'],
    ['turing', false, 'unlocker', 'unlocker'], ['rtx20', true, 'int8', 'int8'],
    ['ampere', true, 'int8', 'int8'], ['rtx30', false, 'unlocker', 'unlocker'],
    ['rdna3', true, 'none', 'none'], ['unknown', false, 'none', 'none'], [undefined, true, 'none', 'none'],
  ]) {
    for (const generator of ['default', 'dlss', 'fsr', 'xess']) {
      for (const multiplier of ['off', 'default', '2x', '3x', '4x']) {
        const dlss = ['default', 'dlss'].includes(generator)
        const expected = !dlss || ['off', 'default'].includes(multiplier) ? 'none' : multiplier === '2x' ? two : multi
        const provider = frameGenProvider(arch, int8, multiplier, generator)
        const label = [arch, int8, multiplier, generator].join('/')
        assert.equal(provider, expected, label)
        for (const unlocker of [true, false]) {
          assert.equal(warnNeuralRendering(false, provider, multiplier, unlocker), false, label)
          const warning = expected === 'unlocker' && (unlocker || multiplier === '3x' || multiplier === '4x')
          assert.equal(warnNeuralRendering(true, provider, multiplier, unlocker), warning, label)
        }
      }
    }
  }
})

// The same table as dlss_fg_runtime in the launcher backend.
test('RTX 20/30 load the unlocker only for active DLSS, while INT8 stays available', () => {
  for (const arch of ['turing', 'rtx20', 'ampere', 'rtx30', 'ada', 'rtx40', 'blackwell', 'rtx50', 'rdna3', undefined]) {
    const older = ['turing', 'rtx20', 'ampere', 'rtx30'].includes(arch)
    for (const generator of ['default', 'dlss', 'fsr', 'xess']) {
      for (const rate of ['off', 'default', '2x', '3x', '4x']) {
        const active = !['off', 'default'].includes(rate)
        const dlss = active && ['dlss', 'default'].includes(generator)
        const unlock = dlss && (older || (['ada', 'rtx40'].includes(arch) && rate !== '2x'))
        for (const int8 of [true, false]) {
          const expected = int8 && older && !(active && generator === 'xess') ? 'int8' : unlock ? 'unlocker' : 'none'
          assert.equal(launchHook(arch, int8, rate, generator), expected, [arch, generator, rate, int8].join('/'))
        }
      }
    }
  }
})

test('public runtime plans never recommend standby packages for unaudited overrides', () => {
  const fg = ['streamline', 'mfg', 'dlss-int8', 'xess']
  const plan = (arch, overrides, vendorId = 0x10de) => runtimePlan(packages, { vendorId, arch },
    { ...settings, upscaler: 'fsr', unlocker: true, ...overrides }).recommended.map(pkg => pkg.id).filter(id => fg.includes(id))
  for (const arch of ['turing', 'ampere']) {
    for (const generation of ['off', 'default']) {
      assert.deepEqual(plan(arch, { generation }), [], generation)
      assert.deepEqual(plan(arch, { generation, unlocker: false }), [])
      assert.deepEqual(plan(arch, { generation, customUnlocker: true }), [])
      assert.deepEqual(plan(arch, { generation, neuralRendering: true }), [])
      for (const unlocker of [true, false]) {
        assert.deepEqual(plan(arch, { generation, int8: true, neuralRendering: true, unlocker }), [])
      }
    }
    assert.deepEqual(plan(arch, { generation: '2x', generator: 'fsr' }), [])
    assert.deepEqual(plan(arch, { generation: '2x', neuralRendering: true }), ['streamline'])
    // Streamline stays out of an XeSS run.
    assert.deepEqual(plan(arch, { generation: '2x', generator: 'xess' }), ['xess'])
  }
  for (const arch of ['ada', 'blackwell', 'unknown', undefined]) {
    assert.deepEqual(plan(arch, {}), [], arch)
    assert.deepEqual(plan(arch, { int8: true }), [], arch)
  }
  assert.deepEqual(plan('ampere', { int8: true }, 0x1002), [])
})

test('FG package recommendations never recommend community hooks, including with FSR upscaling', () => {
  for (const [arch, generation, int8, extra] of [
    ['ada', '2x', false, []], ['ada', '3x', false, []], ['blackwell', '4x', false, []],
    ['ampere', '2x', true, []], ['turing', '2x', false, []],
  ]) {
    const gpu = { arch, vendorId: 0x10de }
    const plan = runtimePlan(packages, gpu, { ...settings, upscaler: 'fsr', generation, int8, unlocker: true })
    assert.deepEqual(plan.recommended.map(pkg => pkg.id).filter(id => ['mfg', 'dlss-int8'].includes(id)), extra, arch)
  }
})

test('an installed package with a mismatched hash still needs repair', () => {
  const altered = packages.map(p => ({ ...p, status: p.id === 'fsr' ? 'Installed' : p.id === 'mfg' ? 'Missing' : p.status }))
  const plan = runtimePlan(altered, { vendorId: 0x1002 }, settings)
  assert.deepEqual(plan.pending.map(p => p.id), ['fsr'])
  assert.equal(plan.verified, 2)
})

test('DLSS frame generation alone does not install the DLSS upscaling package', () => {
  for (const upscaler of ['fsr', 'off', 'dlss', 'default']) {
    const plan = runtimePlan(packages, { arch: 'ada', vendorId: 0x10de },
      { ...settings, upscaler, generator: 'dlss', generation: '2x' })
    const ids = plan.recommended.map(pkg => pkg.id)
    assert.equal(ids.includes('streamline'), true)
    assert.equal(ids.includes('dlss'), ['dlss', 'default'].includes(upscaler))
  }
})

test('interrupted switches offer recovery instead of overwriting either profile', () => {
  const profiles = { active: 'Patrol', saved: ['Default'], pending: true }
  const html = renderMods({ ...fixture(), profiles }, '', true, false)
  assert.match(html, /data-action="mods-restore"/)
  assert.doesNotMatch(html, /data-action="mods-(delete|select|new)"/)
  const deleted = renderMods({ ...fixture(), profiles: { active: 'Default', saved: [] } }, '', false, false)
  assert.doesNotMatch(deleted, /Patrol|data-action="mods-delete"/)
})
