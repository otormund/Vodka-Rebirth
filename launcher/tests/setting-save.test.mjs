import assert from 'node:assert/strict'
import { createContext, Script } from 'node:vm'
import test from 'node:test'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'
import { launchFields, fovSlider, friendlyDescriptions, hdrSliderFields, percentageKeys, segmentedTitleControls, titleSwitchOff } from '../src/controls.ts'
import { bindingKeyId, shortcutConflict } from '../src/pages/settings/bindings.ts'
import { settingCopy } from '../src/pages/settings/copy.ts'
import { vendor } from '../src/runtimePlan.ts'

// Evaluate the real launcher handlers without booting Tauri (same pattern as rollback.test.mjs).
const names = [
  'saveTitleSetting', 'formatChoiceLabel', 'settingValue', 'frameGenerationOptions', 'frameGeneratorOptions', 'isNvidiaGpu', 'isIntelGpu',
  'detectHardware', 'compactGpuName', 'getFieldDimState', 'renderTitleSettingRow', 'isAutoDefault', 'defaultChoiceLabel', 'refreshSettings',
  'formatSliderReadout', 'selectedFrameGenProvider', 'frameGenProvider', 'launchHook', 'selectedLaunchHook', 'unlockerRelevant', 'warnNeuralRendering', 'neuralRenderingWarning',
  'saveSegmentedSetting', 'setLaunchOptionValue', 'decorateRow',
]
const variables = ['TITLE_CASE']
const launcherState = statements.find(node => ts.isClassDeclaration(node) && node.name.text === 'LauncherState')
const pending = launcherState.members.find(member => member.name.text === 'hardwarePending')
assert.equal(pending.initializer.kind, ts.SyntaxKind.TrueKeyword)
const parts = statements.filter(node =>
  (ts.isFunctionDeclaration(node) && names.includes(node.name?.text)) ||
  (ts.isVariableStatement(node) && variables.includes(node.declarationList.declarations[0].name.getText())))
assert.equal(parts.length, names.length + variables.length)
const script = new Script(launcherScript(parts.map(node => node.getText().replace(/^export /, '')).join('\n')), { filename: 'launcher:settings' })

function launcher(hardware, saved) {
  const state = {
    values: { ...saved }, pendingSettingWrites: {}, settingsRequest: 0, settingFlushTimer: undefined,
    definitions: new Map([
      ['frame_generation', { key: 'frame_generation', label: 'Frame generation' }], ['frame_generator', { key: 'frame_generator', label: 'Frame generator' }],
      ['hdr', { label: 'HDR' }], ['display_mode', { label: 'Display mode' }], ['texture_detail', { label: 'Texture detail' }],
    ]),
    bindingKeyId, shortcutConflict, settingCopy, friendlyDescriptions, hdrSliderFields, segmentedTitleControls, titleSwitchOff, t: text => text, flashes: [],
    vendor, hardware, hardwarePending: !hardware, runtimesChecked: true, packages: [{ id: 'streamline', status: 'Verified' }, { id: 'xess', status: 'Verified' }], notices: [], setNotice(text) { state.notices.push(text) }, drawSettingsTabContent() {},
    flushSettingWrites(message) {
      state.flashes.push(message)
      state.batch = { ...state.pendingSettingWrites }
      state.pendingSettingWrites = {}
    },
    window: {
      clearTimeout() { state.timer = undefined },
      setTimeout(callback) { state.timer = callback },
    },
  }
  script.runInContext(createContext(state))
  return state
}

test('the overlay can still take F5 through F8, including the default first-person key', () => {
  for (const key of ['f5', 'f6', 'f7', 'f8']) {
    const app = launcher(undefined, {})
    app.saveTitleSetting('panel_key', key)
    assert.deepEqual(app.batch, { panel_key: key })
    assert.equal(shortcutConflict(app.values, key), true)
  }
  assert.equal(shortcutConflict({ panel_key: 'f7' }, 'f7', 'first_person_key'), false)
})

test('reset restores a shortcut even if an action now uses its default key', () => {
  const app = launcher(undefined, { panel_key: 'f12', first_person_key: 'off' })
  app.bindingsState = { keys: { MoveUp: ['0x78'], MoveDown: ['F7'] } }
  for (const [key, defaultDetail] of [['panel_key', 'f9'], ['first_person_key', 'f7']]) {
    app.definitions.set(key, { key, defaultDetail })
    app.saveTitleSetting(key, 'default')
    assert.deepEqual(app.batch, { [key]: 'default' })
    assert.equal(app.values[key], undefined)
  }
})

test('the camera hint advertises F7 only while it switches views', () => {
  const app = launcher(undefined, {})
  Object.assign(app, {
    config: { launch: {} }, icons: {}, tx: String, esc: String, percentageKeys,
    displayChoice: app.settingValue, isTitleModified: () => false, renderSwitch: () => '',
  })
  const render = () => app.renderTitleSettingRow({ key: 'first_person', label: 'First-person view' })
  assert.match(render(), /F7/)
  app.values.panel_key = 'f7'
  assert.doesNotMatch(render(), /F7/)
  app.values = { first_person_key: 'off' }
  assert.doesNotMatch(render(), /F7/)
})

const intel = { vendorId: 0x8086, gpu: 'Intel Arc B580' }, amd = { vendorId: 0x1002 }, nvidia = { vendorId: 0x10de, arch: 'ada' }

test('DLSS model selectors follow RR without losing the SR fallback', () => {
  const app = launcher(nvidia, { upscaler: 'dlss', ray_reconstruction: 'on' })
  app.config = { launch: { dlssPreset: 'K', rrPreset: 'F' } }
  const locked = key => app.getFieldDimState(key).disabled
  for (const up of ['dlss', 'default', 'off', 'fsr', 'xess']) {
    app.values.upscaler = up
    const available = ['dlss', 'default'].includes(up)
    for (const rr of ['on', 'off', 'default']) {
      app.values.ray_reconstruction = rr
      assert.equal(locked('dlssPreset'), !available || rr === 'on')
      assert.equal(locked('rrPreset'), !available || rr !== 'on')
    }
  }
  app.hardware = amd
  app.values.upscaler = 'default'
  app.values.ray_reconstruction = 'on'
  assert.ok(locked('rrPreset') && locked('dlssPreset'))
  assert.deepEqual(app.config.launch, { dlssPreset: 'K', rrPreset: 'F' })
})

test('the per-row reset shortcut cannot clear a locked DLSS choice', () => {
  const app = launcher(nvidia, { upscaler: 'dlss', ray_reconstruction: 'on' })
  for (const key of ['dlssPreset', 'rrPreset']) {
    const revert = { disabled: true }
    const row = { querySelector: () => ({ querySelector: () => revert }) }
    app.decorateRow(row, key)
    assert.equal(revert.disabled, true)
  }
})

test('DLSS model choices match NGX 310.9.16', () => {
  const options = key => Object.fromEntries(launchFields.find(field => field.key === key).choices)
  assert.deepEqual(options('rrPreset'), {
    auto: 'Auto', F: 'F · Transformer Gen 2', E: 'E · Transformer Gen 1', D: 'D · Transformer Gen 1', default: 'NVIDIA default',
  })
  assert.deepEqual(options('dlssPreset'), {
    default: 'Auto', M: 'M · Transformer Gen 2', L: 'L · Transformer Gen 2', K: 'K · Transformer Gen 1', J: 'J · Transformer Gen 1',
  })
})

function detecting(tab, saved) {
  const app = launcher(undefined, saved)
  const probe = Promise.withResolvers()
  Object.assign(app, {
    tab, probe, config: { paths: { dataDir: 'A' }, launch: {} }, savingCount: 0,
    invoke(command) { assert.equal(command, 'hardware_info'); return probe.promise },
    refreshDisplays: async () => {}, updateChrome() {}, updateFactsBar() {}, el() {},
    updateQuickGraphics() { app.drawSettingsTabContent() },
    drawSettingsTabContent() { app.html = app.renderTitleSettingRow(app.definitions.get('frame_generator')) + app.renderTitleSettingRow(app.definitions.get('frame_generation')) },
    renderSegmentedHtml(_kind, key, _current, _options, disabled) {
      return key.startsWith('frame_gen') ? key + (disabled ? '-disabled' : '-enabled') : ''
    },
    icons: {}, friendlyDescriptions: {}, esc: String, tx: String, isTitleModified: () => true,
    percentageKeys: new Set(), displayChoice: app.settingValue, renderResolutionSelectHtml: () => '', renderUpscalerModeSelectHtml: () => '',
    consoleField: { label: 'Console profile', description: '' }, renderConsoleProfileControl: () => '',
    renderPresetRow: () => '', runtimeNote: () => '', renderFitHint: () => '',
  })
  if (tab === 'Play') app.updateQuickGraphics()
  else app.drawSettingsTabContent()
  app.done = app.detectHardware()
  return app
}

test('Graphics controls wait for GPU detection before accepting Auto or reset, then save once', async () => {
  for (const [tab, gpu, amount] of [['Play', amd, '3x'], ['Settings', intel, '4x']]) {
    const app = detecting(tab, { frame_generator: 'xess', frame_generation: amount })
    assert.match(app.html, /frame_generator-disabled/)
    if (tab === 'Settings') assert.match(app.html, /data-revert-key="frame_generator"[^>]* disabled>/)
    app.probe.resolve(gpu)
    await app.done
    assert.match(app.html, tab === 'Play' ? /frame_generation-enabled/ : /frame_generator-enabled/)
    assert.doesNotMatch(app.html, /data-revert-key="frame_generator"[^>]* disabled>/)
    assert.equal(app.settingValue('frame_generation'), amount)
    assert.equal(app.flashes.length, 0)
    app.saveTitleSetting('frame_generator', 'default')
    assert.equal(app.batch, undefined)
    assert.equal(app.settingValue('frame_generation'), amount)
    app.saveTitleSetting('frame_generation', '2x')
    app.saveTitleSetting('frame_generator', 'default')
    assert.deepEqual(app.batch, { frame_generator: 'default' })
    assert.equal(app.flashes.length, 2)
  }
})

test('NVIDIA, unknown and failed probes unlock Auto without rewriting high multipliers', async () => {
  for (const gpu of [nvidia, { gpu: null }, undefined]) {
    const app = detecting('Play', { frame_generator: 'xess', frame_generation: '4x' })
    if (gpu) {
      app.probe.resolve(gpu)
      await app.done
    } else {
      app.probe.reject(new Error('GPU unavailable'))
      await assert.rejects(app.done, /GPU unavailable/)
      assert.equal(app.compactGpuName(undefined), 'No GPU reported')
    }
    assert.match(app.html, /frame_generation-enabled/)
    assert.equal(app.flashes.length, 0)
    app.saveTitleSetting('frame_generator', 'default')
    assert.equal(app.batch, undefined)
    assert.equal(app.settingValue('frame_generation'), '4x')
    assert.match(app.notices.at(-1), /unavailable/)
  }
})

test('probe completion cannot edit an Auto profile loaded during startup or undo a later Off choice', async () => {
  const app = detecting('Settings', { frame_generator: 'xess', frame_generation: '3x' })
  app.config.paths.dataDir = 'B'
  app.values = { frame_generation: '4x' }
  app.probe.resolve(amd)
  await app.done
  assert.deepEqual(app.values, { frame_generation: '4x' })
  assert.equal(app.flashes.length, 0)

  const off = detecting('Play', { frame_generation: '4x' })
  off.saveTitleSetting('frame_generation', 'default')
  off.probe.resolve(intel)
  await off.done
  assert.match(off.html, /frame_generation-enabled/)
  assert.deepEqual(off.batch, { frame_generation: 'default' })
  assert.equal(off.flashes.length, 1)
})

test('a debounced edit invalidates an older read and keeps its timer when detection settles', async () => {
  const app = detecting('Play', { frame_generation: '3x' })
  const read = Promise.withResolvers()
  app.invoke = command => {
    if (command === 'load_vram_observed') return Promise.resolve(null)
    assert.equal(command, 'load_settings')
    return read.promise
  }
  const loading = app.refreshSettings()
  app.saveTitleSetting('gamma', '15', undefined, 180)
  read.resolve({ gamma: '1', frame_generation: '4x' })
  app.probe.resolve(amd)
  await Promise.all([loading, app.done])
  assert.deepEqual(app.values, { gamma: '15', frame_generation: '3x' })
  assert.equal(app.flashes.length, 0)
  app.timer()
  assert.deepEqual(app.batch, { gamma: '15' })
})

test('switching from XeSS 4x to Auto requires an explicit supported multiplier first', () => {
  const app = launcher(intel, { frame_generator: 'xess', frame_generation: '4x' })
  assert.ok(!app.frameGenerationOptions().find(opt => opt.value === '4x').disabled)
  app.saveTitleSetting('frame_generator', 'default')
  assert.equal(app.batch, undefined)
  assert.equal(app.settingValue('frame_generation'), '4x')
  app.saveTitleSetting('frame_generation', '2x')
  app.saveTitleSetting('frame_generator', 'default')
  assert.deepEqual(app.batch, { frame_generator: 'default' })
  assert.equal(app.settingValue('frame_generation'), '2x')
})

test('incompatible generator changes retain the saved multiplier and provider instead of silently clamping', () => {
  for (const [gpu, generator] of [[amd, 'default'], [intel, 'fsr'], [nvidia, 'xess']]) {
    const app = launcher(gpu, { frame_generator: 'dlss', frame_generation: '3x' })
    app.saveTitleSetting('frame_generator', generator)
    assert.equal(app.batch, undefined)
    assert.equal(app.settingValue('frame_generation'), '3x')
    assert.equal(app.settingValue('frame_generator', 'saved'), 'dlss')
    assert.match(app.notices.at(-1), /unavailable/)
  }
})

test('native and compatible generator choices save without rewriting a supported multiplier', () => {
  for (const [gpu, generator, amount] of [
    [{ ...nvidia, arch: 'blackwell' }, 'default', '4x'],
    [intel, 'xess', '4x'], [amd, 'default', '2x'], [amd, 'default', 'off'],
  ]) {
    const app = launcher(gpu, { frame_generator: 'dlss', frame_generation: amount })
    app.saveTitleSetting('frame_generator', generator)
    assert.equal(app.settingValue('frame_generation'), amount)
    assert.deepEqual(app.batch, { frame_generator: generator })
  }
})

test('Raw reflections can be changed only on NVIDIA with DLSS and Ray Reconstruction on', () => {
  const dim = (gpu, values) =>
    Object.assign(launcher(gpu, values), {
      config: { launch: {} }, t: (text, ...args) => text.replace(/\{(\d)\}/g, (_, i) => args[i]),
    }).getFieldDimState('raw_reflections')
  for (const upscaler of ['default', 'dlss']) {
    assert.ok(!dim(nvidia, { upscaler, ray_reconstruction: 'on' })?.disabled, upscaler)
  }
  for (const upscaler of ['fsr', 'xess', 'off']) {
    assert.equal(dim(nvidia, { upscaler, ray_reconstruction: 'on' }).offHint, 'Only when Upscaler is set to DLSS or Auto.')
  }
  for (const rr of ['default', 'off']) {
    const off = dim(nvidia, { upscaler: 'dlss', ray_reconstruction: rr, raw_reflections: 'on' })
    assert.equal(off.disabled, true)
    assert.match(off.offHint, /Turn on .*Ray Reconstruction.* first/)
  }
  for (const gpu of [amd, intel]) {
    assert.equal(dim(gpu, { upscaler: 'dlss', ray_reconstruction: 'on' }).disabled, true)
  }
})

test('manual FG and INT8 changes cannot auto-enable the legacy unlocker; explicit Off remains available', () => {
  for (const arch of ['ada', 'blackwell', 'ampere', 'turing']) {
    const app = launcher({ ...nvidia, arch }, { neural_rendering: 'on', frame_generation: '2x' })
    const launch = { useMfgUnlocker: true, dlssInt8: 'm-int8' }
    const writes = []
    Object.assign(app, {
      hardwarePending: false, config: { launch }, tx: String, launchFields: [],
      saveConfig: async () => { writes.push({ ...launch }) }, refreshSettingsViewPreservingFocus() {},
    })
    assert.equal(app.getFieldDimState('useMfgUnlocker').disabled, false)
    assert.equal(app.getFieldDimState('dlssInt8').disabled, false)
    app.saveSegmentedSetting('frame_generation', '3x')
    assert.equal(launch.useMfgUnlocker, true, 'legacy preference not silently changed')
    if (arch !== 'blackwell') assert.equal(app.settingValue('frame_generation'), '2x')
    app.setLaunchOptionValue('useMfgUnlocker', false)
    app.setLaunchOptionValue('dlssInt8', 'off')
    assert.deepEqual(writes.at(-1), { useMfgUnlocker: false, dlssInt8: 'off' })
    assert.equal(app.getFieldDimState('useMfgUnlocker').disabled, true)
    assert.equal(app.getFieldDimState('dlssInt8').disabled, true)
    const before = writes.length
    app.setLaunchOptionValue('useMfgUnlocker', true)
    app.setLaunchOptionValue('dlssInt8', 'm-int8')
    assert.equal(writes.length, before)
    assert.equal(launch.useMfgUnlocker, false)
    app.saveSegmentedSetting('frame_generation', 'default')
    assert.equal(launch.useMfgUnlocker, false)
    app.saveSegmentedSetting('frame_generator', 'fsr')
    assert.equal(app.settingValue('frame_generator'), 'fsr')
    app.saveSegmentedSetting('frame_generation', '2x')
    assert.equal(app.settingValue('frame_generation'), '2x')
    assert.equal(launch.useMfgUnlocker, false)
  }
})

test('the save confirmation names the selected default option', () => {
  for (const [key, label] of [['frame_generation', 'Frame generation'], ['display_mode', 'Display mode'], ['texture_detail', 'Texture quality']]) {
    const app = launcher(nvidia, {})
    const clicked = segmentedTitleControls[key].find(opt => opt.value === 'default')
    assert.notEqual(clicked.label, 'Auto')
    app.saveTitleSetting(key, clicked.value)
    assert.deepEqual(app.flashes, [label + ': ' + clicked.label])
  }
})

test('switching HDR off confirms Off, the label of the switch position', () => {
  const app = launcher(nvidia, { hdr: 'on' })
  app.saveTitleSetting('hdr', titleSwitchOff.hdr)
  assert.deepEqual(app.flashes, ['HDR: Off'])
})

test('HDR controls remain gated and use the runtime choices in the split renderer', () => {
  const app = launcher(nvidia, { hdr: 'default' })
  Object.assign(app, {
    config: { launch: {} }, fovSlider, percentageKeys,
    t: (text, ...args) => text.replace(/\{(\d+)\}/g, (_, index) => String(args[Number(index)])),
  })
  for (const [key, choices, expected] of [
    ['hdr_peak_brightness', ['400', '1000', '4000'], '1000 nits'],
    ['hdr_black_level', ['0', '5', '10'], '5'],
    ['hdr_brightness', ['0', '50', '100'], '50'],
    ['hdr_paper_white', ['80', '200', '400'], '200 nits'],
  ]) {
    app.definitions.set(key, { choices, defaultDetail: choices[1] })
    for (const hdr of ['default', 'off', 'on']) {
      app.values.hdr = hdr
      assert.equal(app.getFieldDimState(key).disabled, hdr !== 'on', `${key}: ${hdr}`)
    }
    assert.equal(app.formatSliderReadout(key, choices[1]).text, expected)
    const reset = app.formatSliderReadout(key, 'default')
    assert.equal(reset.index, 0)
    assert.equal(reset.text, `Auto (${expected})`)
    assert.equal(app.formatSliderReadout(key, choices[0]).index, 1)
  }
})

test('save feedback follows non-default option labels and retains ordinary Auto labels', () => {
  for (const [key, value, label] of [
    ['texture_detail', '1 level down', 'Half'], ['texture_detail', '2 levels down', 'Quarter'],
    ['panel_key', 'f12', 'F12'], ['panel_key', 'pageup', 'Page Up'], ['panel_key', 'off', 'Off'],
    ['perf_alerts', 'always', 'Always'], ['upscaler', 'off', 'Game Default (TAAU)'], ['taa', '0', 'Off'], ['taa', '1', 'On'], ['taa', '2', 'On (alternate)'], ['motion_blur', 'default', 'Auto'],
  ]) {
    const app = launcher(nvidia, {})
    app.saveTitleSetting(key, value)
    assert.deepEqual(app.flashes, [settingCopy[key].label + ': ' + label])
    assert.equal(app.batch[key], value)
  }
})

test('the save flash uses the short label and keeps the full detail in the tooltip', () => {
  const pill = { classList: { add() {}, remove() {}, toggle() {} } }
  const state = {
    el: () => pill, tab: 'Settings', savingCount: 0, tx: String, t: String,
    saveFlashText: 'Saved · Frame generation: 3×',
  }
  const update = statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'updateSyncPill')
  new Script(launcherScript(update.getText())).runInNewContext(state)
  state.updateSyncPill()
  assert.match(pill.innerHTML, /<span>Saved<\/span>/)
  assert.doesNotMatch(pill.innerHTML, /Frame generation/)
  assert.equal(pill.title, state.saveFlashText)
  state.saveFlashText = ''
  state.updateSyncPill()
  assert.equal(pill.title, 'Changes save automatically')
})

function experimentalFixture(gpu, selected, saved = {}, options = {}) {
  const app = launcher(gpu, saved)
  app.config = { launch: {} }
  app.boot = { platform: { experimentalRuntimeImport: true, runnerChoices: [] } }
  const available = options.available ?? true
  const reasons = options.reasons ?? ['ready', 'ready']
  app.experimentalActivation = { available, selected, reviewRequired: options.reviewRequired ?? false,
    lanes: ['dlss-latewarp', 'dlss-nr', 'dlss-nr-compat'].map((id, i) => ({
      id, eligible: available && reasons[i] === 'ready', reason: reasons[i] ?? 'unsupportedHardware',
    })),
  }
  return app
}

test('signed Neural Rendering is enabled only on the selected compatible lane and with all FG off', () => {
  const rtx = { ...nvidia, arch: 'blackwell', gpu: 'NVIDIA GeForce RTX 5070 Ti' }
  for (const upscaler of ['default', 'dlss', 'fsr', 'xess', 'off', 'unknown']) {
    const app = experimentalFixture(rtx, 'dlss-nr', { upscaler })
    const compatible = !['off', 'unknown'].includes(upscaler)
    assert.equal(app.getFieldDimState('neural_rendering').disabled, !compatible)
    assert.equal(app.getFieldDimState('neural_rendering_scale').disabled, true)
    app.saveTitleSetting('neural_rendering', 'on')
    assert.equal(app.settingValue('neural_rendering') === 'on', compatible)
    if (!compatible) continue
    assert.equal(app.getFieldDimState('neural_rendering_scale').disabled, false)
    app.saveTitleSetting('neural_rendering_scale', '25%')
    assert.deepEqual(app.batch, { neural_rendering_scale: '25%' })
    for (const frame_generator of ['default', 'dlss', 'fsr', 'xess']) {
      app.values.frame_generator = frame_generator
      app.values.frame_generation = '2x'
      assert.equal(app.getFieldDimState('neural_rendering_scale').disabled, true)
      assert.equal(app.getFieldDimState('neural_rendering').disabled, false)
      assert.match(app.getFieldDimState('neural_rendering').offHint, /Frame Generation.*Off/)
    }
    app.saveTitleSetting('neural_rendering', 'off')
    assert.deepEqual(app.batch, { neural_rendering: 'off' })
    assert.equal(app.values.frame_generation, '2x')
  }
  assert.equal(titleSwitchOff.neural_rendering, 'off')
  assert.deepEqual(segmentedTitleControls.neural_rendering_scale.map(o => o.value), ['default', '75%', '50%', '25%'])
})

test('unsigned, missing, review-needed, unsupported or unpaired experimental lanes cannot enable graphics', () => {
  for (const [selected, options] of [
    [null, {}], ['dlss-nr-compat', {}], ['dlss-latewarp', { reviewRequired: true }],
    ['dlss-latewarp', { available: false, reasons: ['releaseRequired', 'releaseRequired'] }],
    ['dlss-latewarp', { reasons: ['driverRequired', 'unsupportedHardware'] }],
    ['dlss-latewarp', { reasons: ['notDownloaded', 'unsupportedHardware'] }],
  ]) {
    const app = experimentalFixture(nvidia, selected, {}, options)
    for (const key of ['frame_warp', 'neural_rendering']) {
      assert.equal(app.getFieldDimState(key).disabled, true)
      app.saveTitleSetting(key, 'on')
      assert.equal(app.batch, undefined)
      app.values[key] = 'on'
      assert.equal(app.getFieldDimState(key).disabled, false)
      app.saveTitleSetting(key, 'off')
      assert.deepEqual(app.batch, { [key]: 'off' })
      delete app.batch
    }
  }
})

test('Frame Warp requires exact consent and a compatible upscaler, regardless of verified legacy inventory', () => {
  for (const upscaler of ['default', 'dlss', 'fsr', 'xess', 'off']) {
    for (const frame_generation of ['default', 'off', '2x', '3x', '4x']) {
      const app = experimentalFixture(nvidia, 'dlss-latewarp', { upscaler, frame_generation })
      const allowed = upscaler !== 'off' && ['off', 'default'].includes(frame_generation)
      assert.equal(app.getFieldDimState('frame_warp').disabled, !allowed)
      assert.equal(app.getFieldDimState('frame_warp_reach').disabled, true)
      app.saveTitleSetting('frame_warp', 'on')
      assert.equal(app.settingValue('frame_warp') === 'on', allowed)
      assert.equal(app.getFieldDimState('frame_warp_reach').disabled, !allowed)
      assert.equal(app.settingValue('frame_generation'), frame_generation)
    }
  }
  const app = experimentalFixture(nvidia, 'dlss-latewarp', { frame_warp: 'on', upscaler: 'off' })
  assert.equal(app.getFieldDimState('frame_warp').disabled, false)
  assert.match(app.getFieldDimState('frame_warp').offHint, /Choose DLSS/)
  assert.equal(app.getFieldDimState('frame_warp_reach').disabled, true)
  assert.equal(titleSwitchOff.frame_warp, 'off')
  app.saveTitleSetting('frame_warp', 'off')
  assert.deepEqual(app.batch, { frame_warp: 'off' })
})
test('the FPS cap control offers exactly the runtime frame_rate choices, 120 included', async () => {
  const { readFileSync } = await import('node:fs')
  const rust = readFileSync(new URL('../../crates/larp-game/src/settings.rs', import.meta.url), 'utf8')
  const block = rust.slice(rust.indexOf('key: "frame_rate"'))
  const choices = [...block.slice(0, block.indexOf('when:')).matchAll(/c\("(\d+)", \d+\.0\)/g)].map(match => match[1])
  assert.deepEqual(choices, ['20', '30', '40', '60', '120'])
  assert.deepEqual(segmentedTitleControls.frame_rate.map(option => option.value), ['default', ...choices])
  assert.deepEqual(segmentedTitleControls.frame_rate.slice(1).map(option => option.label), choices)
})

const writeHandlers = ['applySetupFix', 'applyPresetSettings', 'flushSettingWrites', 'reportSaveFailure',
  'saveConfig', 'listenForClose', 'closeAfterSaving', 'flushPendingWrites', 'runAction']
const writesScript = new Script(launcherScript(statements
  .filter(node => ts.isFunctionDeclaration(node) && writeHandlers.includes(node.name?.text))
  .map(node => node.getText().replace(/^export /, '')).join('\n')))

function writeFixture() {
  const calls = [], notices = []
  const appWindow = {
    async onCloseRequested(handler) { appWindow.request = handler; return () => calls.push('unlisten') },
    async close() { calls.push('close') },
  }
  const app = {
    config: { activeProfile: 'Mine', paths: { dataDir: 'data' }, launch: { console: 'series-x' } },
    values: { bvh_quality: 'ultra' }, pendingSettingWrites: {}, settingsRequest: 0, savingCount: 0,
    setupResults: {}, tab: 'System', structuredClone, t: String, el() {}, updateSyncPill() {},
    configQueue: Promise.resolve(), settingsQueue: Promise.resolve(), bindingsQueue: Promise.resolve(),
    renderPane() {}, refreshSettings() {}, flashSaved() {}, window: { clearTimeout() {} },
    setTimeout, clearTimeout, CLOSE_FLUSH_TIMEOUT_MS: 5000,
    recommendedPreset: () => ({ console: 'series-s', texture: 'default' }),
    consoleProfileEdit: console => ({ launch: { console }, settings: { bvh_quality: 'default' } }),
    setNotice(error) { notices.push(String(error)) }, notices, calls, appWindow,
    closing: false, closeFlushFailed: false, closeListener: undefined, updateLocksClose: () => false,
    isTauri: () => true, getCurrentWindow: () => appWindow,
    async invoke(cmd, args) {
      if (cmd === 'save_config') calls.push(args.config.launch.console)
      else if (cmd === 'save_settings') {
        calls.push({ ...args.changes })
        return app.saveIni()
      } else if (cmd === 'finish_close') {
        calls.push('finish_close')
        return app.finishClose ? app.finishClose() : true
      } else assert.fail(cmd)
    },
  }
  writesScript.runInNewContext(app)
  return app
}

test('PC Setup rolls back the saved console and reports a rejected INI write', async () => {
  const app = writeFixture()
  app.saveIni = () => { throw Error('settings.ini read only') }
  assert.equal(await app.applySetupFix('preset'), false)
  assert.deepEqual(app.calls, ['series-s', { bvh_quality: 'default' }, 'series-x'])
  assert.equal(app.config.launch.console, 'series-x')
  assert.match(app.setupResults.preset, /read only/)
  assert.match(app.notices[0], /read only/)
})

test('custom and native close drain debounce timers and call finish_close without unlistening', async () => {
  for (const native of [false, true]) {
    const app = writeFixture()
    const ini = Promise.withResolvers()
    app.saveIni = () => ini.promise
    app.settingFlushTimer = 1
    app.colorSaveTimer = 2
    app.pendingSettingWrites.gamma = '15'
    app.listenForClose()
    const close = native
      ? app.appWindow.request({ preventDefault() { app.calls.push('prevented') } })
      : app.runAction('win-close')
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(app.settingFlushTimer, undefined)
    assert.equal(app.colorSaveTimer, undefined)
    assert.deepEqual(app.calls, [...(native ? ['prevented'] : []), 'series-x', { gamma: '15' }])
    app.pendingSettingWrites.gamma = '16'
    app.settingFlushTimer = 3
    ini.resolve({ gamma: '15' })
    await close
    // Listener stays registered and window closes via finish_close (safe across F5 reload and busy refusals).
    assert.deepEqual(app.calls.slice(-2), [{ gamma: '16' }, 'finish_close'])
    assert.ok(!app.calls.includes('unlisten'))
    assert.ok(!app.calls.includes('close'))
    assert.ok(app.closeListener)
  }
})

test('a failed close flush keeps the window open, skips finish_close, and lets a second close exit', async () => {
  const app = writeFixture()
  app.saveIni = () => { throw Error('write failed') }
  app.pendingSettingWrites.gamma = '15'
  app.listenForClose()
  await app.appWindow.request({ preventDefault() { app.calls.push('prevented') } })
  assert.deepEqual(app.calls, ['prevented', { gamma: '15' }])
  assert.match(app.notices.at(-1), /write failed/)
  assert.ok(!app.calls.includes('finish_close'))
  // Second close after failure exits without getting stuck forever.
  await app.runAction('win-close')
  assert.equal(app.calls.at(-1), 'finish_close')
})

test('Neural Rendering live tuning controls expose passes, style, strength, detail and preset options', () => {
  const rtx = { ...nvidia, gpu: 'NVIDIA GeForce RTX 5070 Ti' }
  const dim = (gpu, saved = {}) => {
    const app = launcher(gpu, saved)
    app.config = { launch: {} }
    app.boot = { platform: { experimentalRuntimeImport: true, runnerChoices: [] } }
    app.experimentalActivation = { available: true, selected: 'dlss-nr', reviewRequired: false, lanes: [{ id: 'dlss-nr', eligible: gpu === rtx, reason: gpu === rtx ? 'ready' : 'unsupportedHardware' }] }
    return key => app.getFieldDimState(key).disabled
  }
  assert.deepEqual(segmentedTitleControls.neural_rendering_passes.map(o => o.value), ['default', '2x', '3x'])
  assert.deepEqual(segmentedTitleControls.neural_rendering_style.map(o => o.value), ['default', 'standard', 'cinematic'])
  assert.deepEqual(segmentedTitleControls.neural_rendering_strength.map(o => o.value), ['default', '80%', '60%', '40%', '20%'])
  assert.deepEqual(segmentedTitleControls.neural_rendering_detail.map(o => o.value), ['default', '75%', '50%', '25%', '0%'])
  assert.deepEqual(segmentedTitleControls.neural_rendering_local_tone.map(o => o.value), ['default', '25%', '50%', '75%', '100%'])
  assert.deepEqual(segmentedTitleControls.neural_rendering_skin_detail.map(o => o.value), ['default', '0%', '25%', '50%', '75%', '100%'])
  assert.deepEqual(segmentedTitleControls.neural_rendering_auto_mask.map(o => o.value), ['default', 'off'])
  assert.deepEqual(segmentedTitleControls.neural_rendering_preset.map(o => o.value), ['default', 'A', 'B'])
  for (const child of [
    'neural_rendering_passes',
    'neural_rendering_style',
    'neural_rendering_strength',
    'neural_rendering_detail',
    'neural_rendering_local_tone',
    'neural_rendering_skin_detail',
    'neural_rendering_auto_mask',
    'neural_rendering_preset',
  ]) {
    assert.equal(dim(amd, { upscaler: 'fsr', neural_rendering: 'on' })(child), true, child)
    assert.equal(dim(rtx, { upscaler: 'dlss' })(child), true, child)
    assert.equal(dim(rtx, { upscaler: 'dlss', neural_rendering: 'on' })(child), false, child)
    assert.equal(dim(rtx, { upscaler: 'off', neural_rendering: 'on' })(child), true, child)
  }
})

test('Allow tearing shows the VSync precedence instead of rewriting either choice (#4933)', () => {
  const app = launcher(nvidia, {})
  const launch = { vsync: false, allowTearing: true }
  Object.assign(app, {
    hardwarePending: false, config: { launch }, tx: String, launchFields: [],
    saveConfig: async () => {}, refreshSettingsViewPreservingFocus() {},
  })
  assert.equal(app.getFieldDimState('allowTearing').disabled, false)
  // The runtime paces with VSync whenever LARP_VSYNC is set, so the tearing
  // row is dimmed with an explanation while VSync is on. The saved value is
  // never rewritten: settings and profiles saved with both on keep it,
  // and trying VSync once no longer clears the tearing choice (#4933).
  app.setLaunchOptionValue('vsync', true)
  assert.equal(launch.allowTearing, true, 'turning VSync on keeps the saved tearing choice')
  const dim = app.getFieldDimState('allowTearing')
  assert.equal(dim.disabled, true)
  assert.match(dim.offHint, /VSync/)
  app.setLaunchOptionValue('vsync', false)
  assert.equal(launch.allowTearing, true)
  assert.equal(app.getFieldDimState('allowTearing').disabled, false, 'the row returns with its value after VSync is off')
  // A config loaded with both on never goes through the click handler and
  // still shows the dimmed row.
  Object.assign(launch, { vsync: true, allowTearing: true })
  assert.equal(app.getFieldDimState('allowTearing').disabled, true)
  // Tearing already off stays off through a VSync round-trip.
  Object.assign(launch, { vsync: false, allowTearing: false })
  app.setLaunchOptionValue('vsync', true)
  app.setLaunchOptionValue('vsync', false)
  assert.equal(launch.allowTearing, false)
})

test('public experimental switches require the selected eligible signed lane, not installed legacy DLL status', () => {
  const app = launcher({ ...nvidia, gpu: 'NVIDIA GeForce RTX 4050 Laptop GPU' }, { upscaler: 'dlss', frame_generation: 'off' })
  app.config = { launch: {} }
  app.boot = { platform: { experimentalRuntimeImport: true, runnerChoices: [] } }
  app.packages = [{ id: 'dlss-latewarp', status: 'Verified' }, { id: 'dlss-nr-compat', status: 'Verified' }]
  const status = { available: true, selected: null, reviewRequired: false, lanes: [
    { id: 'dlss-latewarp', eligible: true, reason: 'ready' },
    { id: 'dlss-nr', eligible: false, reason: 'unsupportedHardware' },
  ] }
  app.experimentalActivation = status
  assert.equal(app.getFieldDimState('frame_warp').disabled, true)
  app.saveTitleSetting('frame_warp', 'on')
  assert.equal(app.batch, undefined)
  assert.equal(app.getFieldDimState('neural_rendering').disabled, true)
  status.selected = 'dlss-latewarp'
  assert.equal(app.getFieldDimState('frame_warp').disabled, false)
  app.saveTitleSetting('frame_warp', 'on')
  assert.deepEqual(app.batch, { frame_warp: 'on' })
  assert.equal(app.getFieldDimState('frame_warp_reach').disabled, false)
  for (const frame_generator of ['default', 'dlss', 'fsr', 'xess']) {
    app.values.frame_generator = frame_generator
    app.values.frame_generation = '2x'
    assert.equal(app.getFieldDimState('frame_warp').disabled, false)
    assert.equal(app.getFieldDimState('frame_warp_reach').disabled, true)
    assert.match(app.getFieldDimState('frame_warp').offHint, /Frame Generation.*Off/)
  }
  status.selected = null
  assert.equal(app.getFieldDimState('frame_warp').disabled, false)
  app.saveTitleSetting('frame_warp', 'off')
  assert.deepEqual(app.batch, { frame_warp: 'off' })
  assert.equal(app.values.frame_generation, '2x')
})
test('verified installed MFG and INT8 restore explicit original controls and supported FG choices only', () => {
  for (const arch of ['ada', 'ampere', 'turing', 'blackwell']) {
    const app = launcher({ ...nvidia, arch }, { upscaler: 'dlss', frame_generation: 'off' })
    const launch = { useMfgUnlocker: false, dlssInt8: 'off', mfgUnlocker: '' }
    const writes = []
    Object.assign(app, { boot: { platform: { experimentalRuntimeImport: true } }, config: { launch },
      launchFields, launchChoiceLabel: String, saveConfig: async () => { writes.push({...launch}) }, refreshSettingsViewPreservingFocus() {} })
    app.packages.push({ id:'mfg', status:'Verified' }, { id:'dlss-int8', status:'Verified' })
    const older = ['ampere','turing'].includes(arch)
    assert.equal(app.getFieldDimState('useMfgUnlocker').disabled, arch === 'blackwell')
    assert.equal(app.getFieldDimState('dlssInt8').disabled, !older)
    app.setLaunchOptionValue('useMfgUnlocker', true)
    assert.equal(launch.useMfgUnlocker, arch !== 'blackwell')
    assert.equal(app.frameGenerationOptions('dlss').find(o => o.value === '4x').disabled ?? false, false)
    app.setLaunchOptionValue('useMfgUnlocker', false)
    if (arch !== 'blackwell') assert.equal(app.frameGenerationOptions('dlss').find(o => o.value === '4x').disabled, true)
    app.setLaunchOptionValue('dlssInt8', 'm-int8')
    assert.equal(launch.dlssInt8, older ? 'm-int8' : 'off')
    if (older) assert.equal(app.frameGenerationOptions('dlss').find(o => o.value === '2x').disabled ?? false, false)
    assert.equal(launch.useMfgUnlocker, false, 'INT8 and FG edits do not silently enable MFG')
    app.setLaunchOptionValue('dlssInt8', 'off')
    assert.equal(launch.dlssInt8, 'off')
  }
})

test('selected compatible openNR lane enables Neural Rendering only with FG off', () => {
  const gpu = {...nvidia, arch:'ada', gpu:'RTX 4050 Laptop'}
  const selected = experimentalFixture(gpu, 'dlss-nr-compat', { upscaler:'dlss' }, { reasons:['ready','unsupportedHardware','ready'] })
  assert.equal(selected.getFieldDimState('neural_rendering').disabled, false)
  selected.saveTitleSetting('neural_rendering', 'on')
  assert.deepEqual(selected.batch, { neural_rendering:'on' })
  selected.values.frame_generation = '2x'
  assert.equal(selected.getFieldDimState('neural_rendering_scale').disabled, true)
  selected.saveTitleSetting('neural_rendering','off')
  assert.deepEqual(selected.batch, { neural_rendering:'off' })
  assert.equal(selected.values.frame_generation,'2x')
  const notSelected = experimentalFixture(gpu, null, {}, { reasons:['ready','unsupportedHardware','ready'] })
  assert.equal(notSelected.getFieldDimState('neural_rendering').disabled,true)
})
