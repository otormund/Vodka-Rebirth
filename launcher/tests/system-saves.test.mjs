import assert from 'node:assert/strict'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'
import { t } from '../src/i18n.ts'

const names = ['officialRuntimeOffer', 'esc', 'tx', 'renderSetup', 'renderHardware', 'renderSetupRow', 'renderRuntimeRow', 'renderRuntimes',
  'renderRuntimeBadgeHtml', 'runtimeDot', 'refreshPcChecks', 'updateSetupBadge', 'runSetupAction', 'applySetupFix', 'reviewSetupChange', 'applyAllSetupFixes', 'compactGpuName', 'formatBytes', 'larpRootDir',
  'isBulkSetupFix', 'confirmSaveImport', 'confirmSaveRestore', 'slotCount', 'saveDate']
const functions = statements.filter(n => ts.isFunctionDeclaration(n) && names.includes(n.name.text))
assert.equal(functions.length, names.length)
const script = launcherScript(functions.map(n => n.getText().replace(/^export /, '')).join('\n'))

function fixture() {
  const pkg = (id, status) => ({ id, title: id, detail: id, status, missing: [], mismatched: [] })
  const packages = [pkg('agility', 'Verified'), pkg('dlss', 'Installed'), pkg('streamline', 'Missing'), pkg('mfg', 'Missing')]
  const check = (status, id) => ({ status, id, title: id, detail: 'Details' })
  const s = {
    config: { paths: { larpExe: '/install/vodka.exe' } },
    packages, runtimesChecked: true,
    hardware: { logicalCores: 12, os: 'Example OS', vramBytes: 8 * 2 ** 30, gpu: 'Example GPU' },
    setupChecks: [check('ok', 'passed'), check('info', 'note'),
      { ...check('warn', 'driver'), detail: 'Version 550.12. Older than 555.55: update.', fix: 'Update' },
      { ...check('bad', 'problem'), admin: true, reboot: true, fix: 'Fix' }],
    setupResults: {}, icons: { search: '<i-search>', revert: '<i-revert>', refresh: '<i-refresh>' }, backendText: String, getLanguage: () => 'en',
    renderSetupGuide: check => check.guide ? `<details class="setup-guide" data-guide="${check.guide}"></details>` : '',
    t,
    selectedRuntimes: () => ({ recommended: packages.slice(0, 1), optional: packages.slice(1), verified: 1, pending: [] }),
    confirmChange: (heading, body, action) => ({ heading, body, action }),
    confirmAction: (heading, body, action) => ({ heading, body, action }),
  }
  runInNewContext(script, s)
  return s
}

test('System puts failures first, keeps info visible and collapses only successful checks', () => {
  const s = fixture()
  const html = s.renderSetup()
  assert.match(html, /problem<[^]*Admin<[^]*Restart<[^]*data-fix="problem"[^]*driver<[^]*note<[^]*<details id="passed-checks">[^]*1 check passed[^]*>passed</)
  assert.match(html, /Example GPU[^]*8 GB[^]*550\.12[^]*12 threads[^]*Example OS/)
  assert.doesNotMatch(s.renderHardware(), /555\.55/)
  s.hardware = undefined
  s.setupChecks = []
  assert.doesNotMatch(s.renderHardware(), /Example|threads|550\.12|undefined/)
  assert.match(s.renderHardware(), /Not reported/)
})

test('read-only Health recheck shows diagnostic facts without offering or invoking mutations', async () => {
  const s = fixture()
  const calls = []
  const check = (status, id, title, detail) => ({
    status, id, title, detail, fix: null, review: null, restore: false,
    admin: false, reboot: false, pendingRestart: false, guide: null,
  })
  const checks = [
    check('ok', 'memory', 'Memory', '16 GB RAM'),
    check('info', 'driver', 'Driver', 'Not reported'),
    check('warn', 'pagefile', 'Pagefile', 'Commit headroom is limited.'),
    check('bad', 'gamefiles', 'Game files', 'Executable not selected.'),
  ]
  s.config.launch = { console: 'series-s' }
  s.setupChecks = []
  s.setupRevision = 0
  s.tab = 'System'
  s.settingValue = () => 'default'
  s.renderPane = s.updateChrome = () => {}
  s.el = () => null
  s.setNotice = error => assert.fail(String(error))
  s.invoke = async (command, args) => {
    calls.push(command)
    assert.equal(command, 'pc_checks')
    assert.equal(args.config, s.config)
    assert.equal(args.console, 'series-s')
    assert.equal(args.texture, 'default')
    return checks
  }
  s.refreshRuntimes = () => {}
  await s.runSetupAction('setup-recheck')
  assert.deepEqual(calls, ['pc_checks'])
  assert.equal(s.setupLoading, false)
  assert.equal(s.setupChecks, checks)
  assert.equal(s.setupChecks.filter(s.isBulkSetupFix).length, 0)

  const html = s.renderSetup()
  assert.match(html, /data-status="bad"[^]*Game files[^]*Fix needed[^]*Executable not selected\./)
  assert.match(html, /data-status="warn"[^]*Pagefile[^]*Commit headroom is limited\./)
  assert.match(html, /data-status="info"[^]*Driver[^]*Not reported/)
  assert.match(html, /<details id="passed-checks">[^]*1 check passed[^]*data-status="ok"[^]*Memory[^]*16 GB RAM/)
  assert.match(html, /data-action="setup-recheck"/)
  assert.doesNotMatch(html, /data-(?:action="setup-(?:fix|review|restore|apply-all)"|fix=)|Apply all recommended|Restore previous/)
})

test('reviewed PC Setup changes get their own Review and Restore buttons and never join bulk fixes', () => {
  const s = fixture()
  s.setupChecks = [
    { status: 'bad', id: 'pagefile', title: 'Pagefile', detail: 'Tight', admin: true, reboot: true, review: 'Review fix', restore: true, guide: 'pagefile-manual' },
    { status: 'warn', id: 'dxr', title: 'Ray tracing (DXR)', detail: 'Off', admin: true, review: 'Review fix' },
    { status: 'ok', id: 'pagefile2', title: 'Restarted', detail: 'Pending', pendingRestart: true, restore: true },
    { status: 'bad', id: 'hags', title: 'HAGS', detail: 'Off', fix: 'Fix', admin: true, reboot: true },
  ]
  const html = s.renderSetup()
  assert.match(html, /id="setup-review-pagefile" data-action="setup-review" data-fix="pagefile"[^]*<i-search>[^]*Review fix/)
  assert.match(html, /id="setup-restore-pagefile" data-action="setup-restore" data-fix="pagefile"[^]*<i-revert>[^]*Restore previous/)
  assert.match(html, /data-guide="pagefile-manual"/)
  assert.match(html, /id="setup-review-dxr"/)
  assert.doesNotMatch(html, /id="setup-restore-dxr"/)
  assert.match(html, /Restarted<[^]*Restart needed/)
  assert.doesNotMatch(html, /data-action="setup-fix" data-fix="(pagefile|dxr)"/)
  assert.deepEqual(s.setupChecks.filter(s.isBulkSetupFix).map(c => c.id), ['hags'])
  // Even if an older backend still offers a direct fix, the reviewed checks stay out of "Apply all".
  assert.equal(s.isBulkSetupFix({ id: 'pagefile', fix: 'Fix' }), false)
  assert.equal(s.isBulkSetupFix({ id: 'dxr', fix: 'Fix' }), false)
  s.setupBusy = 'dxr'
  assert.match(s.renderSetup(), /id="setup-review-dxr"[^>]*disabled[^]*Checking/)
})

test('System shows the preferred adapter driver even without an NVIDIA setup check', () => {
  const s = fixture()
  s.hardware.driverVersion = '32.0.15.7242 (NVIDIA 572.42)'
  assert.match(s.renderHardware(), /32\.0\.15\.7242 \(NVIDIA 572\.42\)/)
  assert.doesNotMatch(s.renderHardware(), /550\.12|555\.55/)
  s.setupChecks = []
  s.hardware.driverVersion = '32.0.21001.9024'
  assert.match(s.renderHardware(), /32\.0\.21001\.9024/)
})

test('components group by plan and preserve each secondary action and inline progress', () => {
  const s = fixture()
  const html = s.renderRuntimes()
  assert.match(html, /id="runtime-section"[^]*Recommended for your GPU[^]*package-agility[^]*Optional[^]*package-dlss[^]*Needs repair[^]*Repair[^]*package-streamline[^]*Not installed[^]*Install/)
  assert.doesNotMatch(html, /data-runtime="agility"|data-runtime="all"|data-runtime="mfg"|data-runtime="import"|package-mfg|Experimental runtimes|All recommended runtimes are verified/)
  assert.equal(html.match(/data-action="refresh-runtimes"/g)?.length, 1)
  assert.match(html, /class="card-head"[^]*data-action="refresh-runtimes"[^]*Verify all runtimes[^]*Recommended for your GPU/)
  for (const { id } of s.packages.filter(pkg => pkg.id !== 'mfg')) {
    const row = html.split('id="package-' + id + '"')[1].split('</article>')[0]
    assert.ok(row.includes('id="progress-' + id + '"'))
    assert.match(row, /popover="auto"[^]*data-open-runtime-folder[^]*Open folder/)
    assert.doesNotMatch(row, /refresh-runtimes|Verify again/)
  }
  s.runtimeBusy = true
  assert.match(s.renderRuntimes(), /data-action="refresh-runtimes" disabled/)
})

test('Recheck all refreshes both inventories and never wipes a save result', async () => {
  const s = fixture()
  const calls = []
  s.refreshPcChecks = () => calls.push('pc')
  s.refreshRuntimes = () => calls.push('components')
  s.setupResults = { problem: 'previous', 'saves:one': 'imported' }
  s.setupBusy = 'saves-backup'
  await s.runSetupAction('setup-recheck')
  assert.deepEqual(calls, [])
  s.setupBusy = null
  await s.runSetupAction('setup-recheck')
  assert.deepEqual(calls, ['pc', 'components'])
  assert.deepEqual(s.setupResults, { 'saves:one': 'imported' })
})

test('copy confirmation shows escaped source and destination, never replacement or switch messaging', () => {
  const s = fixture()
  const preview={slots:3,source:'A & B',dataDir:'<destination>',newest:1712345000,older:false,replacedSlots:[]}
  const {body}=s.confirmSaveImport(preview)
  assert.match(body,/A &amp; B[^]*&lt;destination&gt;[^]*3 slots[^]*No current slots will be replaced/)
  assert.ok(body.includes(s.saveDate(preview.newest)))
  assert.doesNotMatch(body,/older than yours|Slots that will be replaced|After switching/)
  const restore=s.confirmSaveRestore({slots:1,created:1,id:'restore & undo'})
  assert.match(restore.body,/1 slot[^]*restore &amp; undo[^]*replaces all current saves/)
})

test('PC Setup helper outcomes for a refused approval or a held lock are explained, never an unknown error', async () => {
  // The page imports browser modules; evaluate only this function.
  const { readFileSync } = await import('node:fs')
  const source = readFileSync(new URL('../src/pages/setup-review.ts', import.meta.url), 'utf8')
  const file = ts.createSourceFile('setup-review.ts', source, ts.ScriptTarget.Latest, true)
  const fn = file.statements.find(n => ts.isFunctionDeclaration(n) && n.name?.text === 'setupOutcomeText')
  assert.ok(fn, 'setupOutcomeText')
  const js = ts.transpileModule(fn.getText().replace(/^export /, ''), { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText
  const evaluated = runInNewContext(js + '\nsetupOutcomeText', { t, String })
  const setupOutcomeText = (...args) => ({ ...evaluated(...args) })
  const stale = setupOutcomeText('dxr', false, { outcome: 'stale', code: null })
  assert.deepEqual(setupOutcomeText('dxr', false, { outcome: 'notApproved', code: null }), stale)
  assert.deepEqual(setupOutcomeText('pagefile', true, { outcome: 'notApproved', code: null }), stale)
  const busy = setupOutcomeText('pagefile', false, { outcome: 'busy', code: null })
  assert.deepEqual(busy, { text: t('Another launcher operation is in progress'), error: true })
  for (const outcome of ['busy', 'notApproved']) {
    assert.doesNotMatch(setupOutcomeText('pagefile', false, { outcome, code: null }).text, /could not be started/)
  }
})

test('the shader folder fix only clears the setting and says the old folder was kept', async () => {
  const s = fixture()
  const calls = []
  s.invoke = async cmd => { calls.push(cmd) }
  s.refreshPcChecks = () => {}
  s.updateChrome = () => {}
  s.setNotice = text => calls.push(text)
  s.setupResults = {}
  s.setupChecks = [{ id: 'shader-folder', status: 'bad', fix: 'Use bundled shaders' }]
  s.changePath = async (key, value) => { calls.push([key, value].join('=')); return true }
  await s.runSetupAction('setup-apply-all')
  assert.ok(!calls.includes('shaderReplace='), 'never part of the bulk fix')
  calls.length = 0
  await s.runSetupAction('setup-shader-folder')
  await s.runSetupAction('setup-fix', { dataset: { fix: 'shader-folder' } })
  assert.equal(calls.length, 6)
  for (const start of [0, 3]) {
    assert.equal(calls.slice(start, start + 2).join(), 'check_bundled_shaders,shaderReplace=')
    assert.match(calls[start + 2], /old folder was kept/)
  }
  // The pack is checked again at the click, before the setting changes.
  calls.length = 0
  s.setupResults = {}
  s.invoke = async () => { throw 'The bundled shaders are not complete.' }
  await s.runSetupAction('setup-shader-folder')
  assert.deepEqual(calls, ['The bundled shaders are not complete.'])
  // A failed write says so, with its reason.
  calls.length = 0
  s.setupResults = {}
  s.invoke = async () => {}
  s.changePath = async () => { s.notice = { text: 'Disk full' }; return false }
  await s.runSetupAction('setup-shader-folder')
  assert.deepEqual(calls, ['The shader folder setting was not changed. Disk full'])
})

test('legacy bulk OS changes are not routed; dormant reviewed preview tests preserve lock semantics', async () => {
  const s = fixture()
  const calls = []
  s.runtimeAuto = { async stop() { await Promise.resolve(); calls.push('stopped ' + s.setupBusy) }, settled() {} }
  s.invoke = async (cmd, args) => { calls.push(cmd + ' ' + args.id); return {} }
  s.refreshPcChecks = s.setNotice = s.updateChrome = s.el = () => {}
  s.setupChecks = ['gpupref', 'nvprofile', 'shaders', 'hags'].map(id => ({ id, fix: 'Fix' }))
  await s.runSetupAction('setup-apply-all')
  assert.deepEqual(calls.splice(0), [])
  await s.runSetupAction('setup-fix', { dataset: { fix: 'shaders' } })
  assert.deepEqual(calls.splice(0), [])
  s.setupOutcomeText = () => ({ text: 'Done', error: false })
  s.confirmSetupPreview = () => false
  await s.reviewSetupChange('dxr', false)
  assert.deepEqual(calls.splice(0), ['pc_setup_preview dxr'])
  s.confirmSetupPreview = () => true
  for (const restore of [false, true]) {
    await s.reviewSetupChange('dxr', restore)
    assert.deepEqual(calls.splice(0), ['pc_setup_preview dxr', 'stopped dxr', 'pc_setup_apply dxr'])
  }
  await s.reviewSetupChange('pagefile', false)
  assert.deepEqual(calls, ['pc_setup_preview pagefile', 'pc_setup_apply pagefile'])
})
test('advisories only act on explicit driver and authenticated local shader selections; reject legacy OS actions', async () => {
  const s = fixture()
  const calls = []
  s.config.paths.shaderReplace = '/old/shaders'
  s.config.activeProfile = 'Profile 1'
  s.updateRevision = 0
  s.setupRevision = 0
  s.setupChecks = [{id:'driver', title:'Driver', detail:'Version 550.12.', status:'warn', fix:'Get the latest driver'}, {id:'shader-folder', title:'Shaders', detail:'Switch to the bundled shaders.', status:'bad', fix:'Use bundled shaders'}, {id:'preset', title:'VRAM', detail:'Recommended for 8 GB.', status:'warn', fix:'Apply recommended'}]
  for (const id of ['driver','shader-folder','preset']) assert.ok(s.renderSetup().includes('data-fix="' + id + '"'))
  assert.equal(s.setupChecks.filter(s.isBulkSetupFix).length, 0)
  s.updateChrome = s.refreshPcChecks = s.setNotice = () => {}
  s.invoke = async (cmd, args) => { calls.push([cmd, args]) }
  s.changePath = async (key, value, allowed) => { assert.ok(allowed()); calls.push([key,value]); return true }
  await s.runSetupAction('setup-fix', {dataset:{fix:'driver'}})
  assert.equal(calls.length,1)
  assert.equal(calls[0][0],'open_link')
  assert.equal(calls[0][1].name,'nvidia-driver')
  for (const id of ['hags','gpupref','pagefile','nvprofile','dxr','shaders','gpu']) {
    assert.equal(await s.applySetupFix(id),false,id)
  }
  assert.equal(calls.length,1,'no legacy pc_fix or external link')
  const before = calls.length
  s.invoke = async (cmd, args) => { calls.push([cmd,args]); s.config.paths.shaderReplace = '/new/profile/shaders' }
  assert.equal(await s.applySetupFix('shader-folder'),false)
  assert.equal(calls.length,before+1,'verification must not clear another selection')
  assert.equal(s.config.paths.shaderReplace,'/new/profile/shaders')
  s.invoke = async (cmd,args) => { calls.push([cmd,args]) }
  s.process = {active:true, kind:'shaders'}
  assert.equal(await s.applySetupFix('shader-folder'),false)
  assert.equal(calls.length,before+1,'no action while preparing shaders')
})
