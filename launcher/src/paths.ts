import { confirmAction } from './confirm'
import { esc } from './ui'
import { clearTrimUndo } from './vram-fit'
import { gameTabPathKeys, pathFields, pathsReady } from './controls'
import { refreshDisplays } from './displays'
import { setNotice } from './feedback'
import { t } from './i18n'
import { refreshBindings } from './pages/keybinds'
import { updateFactsBar } from './pages/play'
import { refreshSaveSources } from './pages/saves'
import { drawSettingsTabContent, flushPendingWrites } from './pages/settings'
import { refreshPcChecks, refreshRuntimes } from './pages/system'
import { refreshSettings, saveConfig } from './persistence'
import { el, pathIndicator } from './render'
import { state, type CacheEdit } from './state'
import { type Paths, type RuntimeStatus } from './types'
import { drawCoreMismatch, keepSelectedCore, sameCoreMismatch, updateCoreMismatch } from './core-pairing'
import { views } from './views'
import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'

async function refreshReady(): Promise<void> {
  const allKeys: (keyof Paths)[] = ['gameDir', 'larpExe', 'dataDir', 'cacheDir', 'bindings', 'shaderReplace']
  const snapshot = allKeys.map(k => state.config.paths[k])

  const game = state.config.linux?.gameFile || state.config.paths.gameDir
  const results = await Promise.allSettled(
    allKeys.map((key, i) => key === 'gameDir' && snapshot[i] && (!state.ready || state.firstRunPending)
      ? invoke<string | null>('inspect_game_dir', { path: game })
      : key === 'larpExe' && snapshot[i]
        ? invoke<void>('launch_readiness', { larpExe: snapshot[i] })
        : invoke<void>('check_path', { key, path: key === 'gameDir' ? game : snapshot[i] })),
  )

  if (game !== (state.config.linux?.gameFile || state.config.paths.gameDir)) return
  if (allKeys.some((k, i) => state.config.paths[k] !== snapshot[i])) return

  const wasReady = state.ready
  allKeys.forEach((key, i) => {
    const field = pathFields.find(f => f.key === key)!
    const raw = snapshot[i]
    const res = results[i]
    if (res.status === 'fulfilled') {
      if (field.optional && !raw) {
        state.pathStates[key] = { state: 'optional', detail: key === 'shaderReplace' ? 'Auto' : 'Optional' }
      } else {
        state.pathStates[key] = { state: 'ok', detail: field.optional ? 'Active' : 'Ready' }
        if (key === 'gameDir' && res.value) state.pathStates[key].version = res.value
      }
    } else {
      const reason = String(res.reason ?? 'Invalid path')
      state.pathStates[key] = {
        state: raw ? 'error' : 'missing',
        detail: raw ? reason : 'Not set',
      }
    }
  })

  state.ready = pathsReady('play', state.pathStates)
  if (!state.ready) {
    state.firstRunPending = true
    if (!wasReady && state.tab === 'Settings' && state.settingsTab === 'graphics' && !state.search) state.tab = 'Play'
  }
  if (state.tab === 'Play' && (wasReady !== state.ready || state.firstRunPending)) {
    views.renderPane()
  } else if (state.tab === 'Play') {
    updateFactsBar()
    views.updateChrome()
  } else {
    if (state.tab === 'Settings' && state.settingsTab === 'advanced') drawSettingsTabContent()
    if (state.tab === 'Settings' && (state.settingsTab === 'launcher' || state.search || state.changedOnly)) {
      // A blur can finish validation between mousedown and click. Leave the
      // controls mounted and refresh only the path indicators.
      for (const key of gameTabPathKeys) {
        const status = pathIndicator(key)
        const dot = el('path-dot-' + key)
        const label = el('path-state-' + key)
        if (dot) dot.className = status.dot
        if (label) {
          label.className = status.label
          label.textContent = status.detail
        }
        el('path-' + key)?.setAttribute('aria-invalid', String(status.invalid))
      }
    }
    views.updateChrome()
  }
}

// `allowed` is asked once more right before the setting is written.
function changePath(key: keyof Paths | 'mfgUnlocker', value: string, allowed?: () => boolean): Promise<boolean> {
  if (state.updateInstalling || state.editingProfile) return Promise.resolve(false)
  if (key === 'mfgUnlocker' && value !== '') {
    setNotice(t('Use the installed MFG-Unlocker in System → Runtimes. Clear any custom DLL override.'), true)
    return Promise.resolve(false)
  }
  // Blur starts validation before Open or the profile selector gets the click.
  // A profile swap must wait even for paths that have not reached saveConfig.
  const edit: CacheEdit | undefined = key === 'cacheDir' ? { value } : undefined
  if (edit) state.cacheEdit = edit
  const saved = savePath(key, value, edit, allowed)
  if (edit) edit.saved = saved
  const pending = state.pendingPaths ??= new Set()
  pending.add(saved)
  return saved.finally(() => pending.delete(saved))
}

async function savePath(key: keyof Paths | 'mfgUnlocker', value: string, edit?: CacheEdit, allowed?: () => boolean): Promise<boolean> {
  const revision = state.updateRevision
  const previous = key === 'mfgUnlocker' ? state.config.launch.mfgUnlocker : state.config.paths[key]
  const original = el<HTMLInputElement>('path-' + key)
  const syncInput = (next: string) => {
    const input = edit ? el<HTMLInputElement>('path-cacheDir') : original
    if (input) input.value = input.title = next
  }
  // Registered Windows roots change only through the dedicated native transaction.
  const defaultRoot = key === 'dataDir' ? state.boot?.platform?.defaultDataDir :
    key === 'cacheDir' ? state.boot?.platform?.defaultCacheDir : undefined
  if (defaultRoot && (key === 'dataDir' || key === 'cacheDir')) {
    return selectStateRoot(key, value || defaultRoot, edit, allowed)
  }
  const pending = edit && state.cacheWrite
  if (edit && pending) {
    try {
      await pending.done
    } catch {
      if (edit !== state.cacheEdit || revision !== state.updateRevision) return false
      if (value === pending.value) {
        syncInput(edit.value = state.config.paths.cacheDir)
        return false
      }
    }
    if (edit !== state.cacheEdit || revision !== state.updateRevision) return false
  }
  // #4278: VODKA's own folder, picked by hand, is what a blank setting
  // already uses. Keep it blank so the shader cache key does not change,
  // also when it was saved before.
  const bundled = key === 'shaderReplace' && value !== '' &&
    await invoke<boolean>('is_bundled_shader_dir', { larpExe: state.config.paths.larpExe, path: value }).catch(() => false)
  if (bundled) value = ''
  if (!(key === 'gameDir' && state.config.linux?.gameFile) && value === (edit ? state.config.paths.cacheDir : previous)) {
    if (bundled) {
      syncInput(value)
      setNotice(t('This is VODKA’s bundled shader folder, already used when the setting is blank. The setting stays blank.'))
    }
    if (edit) {
      syncInput(value)
      await refreshReady()
      return edit === state.cacheEdit && revision === state.updateRevision && state.pathStates.cacheDir.state === 'ok'
    }
    return true
  }
  let saved = false
  try {
    let gameFile: string | undefined
    if (key === 'gameDir' && state.config.linux) {
      const resolved = await invoke<[string, string]>('resolve_game_path', { path: value })
      value = resolved[0]
      gameFile = resolved[1]
    } else await invoke<void>('check_path', { key, path: value })
    if (revision === state.updateRevision && (key === 'dataDir' || key === 'bindings' || key === 'gameDir')) {
      await flushPendingWrites()
    }
    if (edit && edit !== state.cacheEdit) return false
    if (allowed && !allowed()) return false
    if (revision !== state.updateRevision) {
      syncInput(key === 'mfgUnlocker' ? state.config.launch.mfgUnlocker : state.config.paths[key])
      return false
    }
    // Without a chosen file, the bindings file follows the game and data folders.
    const reloadBindings = key === 'bindings' || key === 'gameDir' ||
      (key === 'dataDir' && state.config.paths.bindings !== state.bindingsSource?.path)
    const invalidateBindings = () => {
      state.bindingsRevision++
      state.bindingsState = undefined
      state.bindingsSource = undefined
      state.bindingsLoading = false
      state.capturingBind = null
    }
    if (key === 'bindings') invalidateBindings()
    if (key === 'mfgUnlocker') state.config.launch.mfgUnlocker = value
    else if (!edit && key !== 'dataDir' && key !== 'larpExe' && key !== 'gameDir' && key !== 'shaderReplace') state.config.paths[key] = value
    syncInput(value)
    setNotice()
    const label = key === 'mfgUnlocker' ? t('Custom MFG DLL') : pathFields.find(f => f.key === key)?.label
    if (edit) {
      const done = saveConfig(label, { key: 'cacheDir', value })
      state.cacheWrite = { value, done }
      try {
        await done
      } finally {
        state.cacheWrite = undefined
        if (!state.cacheEdit) syncInput(state.config.paths.cacheDir)
      }
    } else if (key === 'dataDir' || key === 'larpExe' || key === 'gameDir' || key === 'shaderReplace') {
      // Staged: a failed write leaves the setting as it was.
      await saveConfig(label, { key, value, gameFile })
      if (reloadBindings) invalidateBindings()
    } else await saveConfig(label)
    saved = true
    if (bundled) setNotice(t('This is VODKA’s bundled shader folder, already used when the setting is blank. The setting stays blank.'))
    if (edit && (edit !== state.cacheEdit || revision !== state.updateRevision)) return false

    if (key === 'dataDir') {
      state.savesExtra = null
      state.saveSourcesRequest++
      state.saveSources = null
      if (state.tab === 'Saves') {
        views.renderPane()
        void refreshSaveSources()
      } else if (state.firstRunPending) {
        void refreshSaveSources().then(() => {
          if (state.tab === 'Play' && state.firstRunPending) views.renderPane()
        })
      }
      state.settingsRequest++
      state.settingsLoaded = false
      state.vramObserved = undefined
      state.values = {}
      // The last used display is remembered beside the settings.
      void refreshDisplays()
      await refreshSettings()
      if (previous) {
        setNotice(t('Data folder changed. Your earlier saves remain in "{0}".', previous))
      }
    }
    if (reloadBindings) await refreshBindings()
    if (key === 'gameDir' || key === 'shaderReplace') void refreshPcChecks(true)
    if (key === 'larpExe') {
      if (state.runtimeAuto?.active) void state.runtimeAuto.stop()
      if (state.coreMismatch) updateCoreMismatch(null)
      state.packages = []
      state.runtimeAuto?.changed()
      state.runtimesChecked = false
      state.runtimeRequest++
      void refreshRuntimes(state.tab === 'System')
      void refreshPcChecks(true)
    }
    if (state.tab === 'Settings' && !edit) drawSettingsTabContent()
    await refreshReady()
    return !edit || state.pathStates.cacheDir.state === 'ok'
  } catch (error) {
    if (edit && (edit !== state.cacheEdit || revision !== state.updateRevision)) return false
    if (edit && !saved) syncInput(edit.value = state.config.paths.cacheDir)
    else if (!edit && (key === 'mfgUnlocker' ? state.config.launch.mfgUnlocker : state.config.paths[key]) === previous) syncInput(previous)
    setNotice(error, true)
    return false
  }
}

// Confirm each folder switch, never use save_config or check_path to register a
// new root. Keep the old path until the native transaction has actually saved it.
async function selectStateRoot(key: 'dataDir' | 'cacheDir', value: string, edit?: CacheEdit,
  allowed?: () => boolean): Promise<boolean> {
  const previous = state.config.paths[key]
  const revision = state.updateRevision
  const prior = [...state.pendingPaths ?? []]
  const syncInput = () => {
    if (edit && state.cacheEdit !== edit) return
    const active = state.config.paths[key]
    if (edit) edit.value = active
    const input = el<HTMLInputElement>('path-' + key)
    if (input) input.value = input.title = active
  }
  const busy = () => state.updateInstalling || state.starting || state.stopping || state.process?.active ||
    state.benchmarkActive || state.runtimeBusy || state.runtimeAuto?.active || state.modsBusy ||
    state.setupBusy || state.experimentalImportPending || state.experimentalActivationPending || state.boot?.platform?.importPath
  const current = () => !busy() && revision === state.updateRevision &&
    state.config.paths[key] === previous && (!edit || state.cacheEdit === edit) && (!allowed || allowed())
  if (busy() || state.editingProfile || state.stateRootChanging) {
    syncInput()
    setNotice(t('Wait for the current task to finish before changing folders.'), true)
    return false
  }
  if (value === previous) {
    syncInput()
    await refreshReady()
    return state.pathStates[key].state === 'ok'
  }
  // Reuse the existing edit lock so Play/profile changes cannot begin while
  // the path transaction is awaiting consent, pending writes, or native I/O.
  state.editingProfile = true
  state.stateRootChanging = true
  views.updateChrome()
  try {
    if (prior.length && (await Promise.all(prior)).includes(false)) return false
    if (!current()) return false
    const warning = key === 'dataDir'
      ? t('Nothing is copied or moved. Saves, settings and key bindings will be loaded from the selected folder.')
      : t('Nothing is copied or moved. A new shader cache may need preparation.')
    const confirmed = await confirmAction(t('Use this folder?'), `
      <p>${esc(t('In use now'))}: <bdi dir="ltr">${esc(previous)}</bdi></p>
      <p>${esc(t('After switching'))}: <bdi dir="ltr">${esc(value)}</bdi></p>
      <p>${esc(warning)}</p>`, t('Use this folder'))
    if (!confirmed || !current()) return false
    await flushPendingWrites()
    if (!current()) return false
    // Serialize alongside every config writer; later queued config snapshots
    // resolve paths against the authoritative result, not the proposed path.
    const run = state.configQueue.then(async () => {
      if (!current()) return false
      const paths = await invoke<Paths>('select_state_root', {
        kind: key === 'dataDir' ? 'data' : 'cache', path: value, expectedPath: previous, confirmed: true,
      })
      state.config.paths = paths
      if (state.boot?.platform) {
        state.boot.platform.dataDir = paths.dataDir
        state.boot.platform.cacheDir = paths.cacheDir
      }
      return true
    })
    state.configQueue = run.then(() => undefined, () => undefined)
    if (!await run) return false
    syncInput()
    // A successful switch, unlike cancellation or rejection, invalidates only
    // state tied to that root. Nothing in the previous folder is migrated.
    if (key === 'dataDir') {
      state.savesExtra = null
      state.saveSourcesRequest++
      state.saveSources = null
      state.saveSourcesNotice = undefined
      state.saveOverview = undefined
      state.saveUndo = undefined
      state.settingsRequest++
      state.settingsLoaded = false
      state.vramObserved = undefined
      state.values = {}
      state.bindingsRevision++
      state.bindingsState = undefined
      state.bindingsSource = undefined
      state.bindingsLoading = false
      state.capturingBind = null
      clearTrimUndo(true)
      void refreshDisplays()
      await refreshSettings()
      await refreshBindings()
      if (state.tab === 'Saves' || state.firstRunPending) void refreshSaveSources()
      setNotice(t('Data folder changed. Your earlier saves remain in "{0}".', previous))
    } else {
      setNotice(t('Saved'))
    }
    if (state.tab === 'Settings') drawSettingsTabContent()
    else views.renderPane()
    await refreshReady()
    return state.pathStates[key].state === 'ok'
  } catch (error) {
    setNotice(error, true)
    return false
  } finally {
    syncInput()
    state.stateRootChanging = false
    state.editingProfile = false
    views.updateChrome()
  }
}

async function pickPath(key: keyof Paths | 'mfgUnlocker'): Promise<boolean | undefined> {
  if (key === 'mfgUnlocker') {
    setNotice(t('Use the installed MFG-Unlocker in System → Runtimes. Clear any custom DLL override.'), true)
    return false
  }
  if (state.updateInstalling || (key === 'larpExe' && state.boot?.platform && !state.boot.platform.pickers.some(([id]) => id === key))) return
  const revision = state.updateRevision
  // A blur save can already be in flight before Browse receives the click.
  if (state.pendingPaths?.size) await Promise.allSettled([...state.pendingPaths])
  if (state.updateInstalling || revision !== state.updateRevision) return
  const before = key === 'cacheDir' ? state.cacheEdit : undefined
  const field = pathFields.find(f => f.key === key)
  const ext = field?.ext
  const locatingCore = key === 'larpExe' && state.firstRunPending
  const currentPath = () => state.config.paths[key]
  const current = currentPath()
  const chosen = await open({
    title: locatingCore ? t('Locate core') : t('Select {0}', t(field?.label ?? key)),
    directory: !ext,
    multiple: false,
    defaultPath: current || undefined,
    filters: ext && !locatingCore ? [{ name: t('{0} files', ext.toUpperCase()), extensions: [ext] }] : undefined,
  })
  if (key === 'cacheDir' && state.cacheEdit !== before) return
  if (revision !== state.updateRevision || typeof chosen !== 'string') return
  // A path save can finish while the native dialog is open.
  if (currentPath() !== current) return
  if (chosen === current && !state.config.linux?.gameFile && (key === 'gameDir' || key === 'larpExe')) {
    await refreshReady()
    return state.pathStates[key].state === 'ok'
  }
  return changePath(key, chosen)
}

export async function resolveCoreMismatch(action: string): Promise<void> {
  const pair = state.coreMismatch
  if (!pair || state.pairingBusy || state.updateInstalling || state.editingProfile || state.pendingPaths?.size) return
  if (action === 'keep') return keepSelectedCore(pair)
  state.pairingBusy = true
  drawCoreMismatch()
  try {
    if (action === 'pick') {
      await pickPath('larpExe')
    } else if (action === 'switch' && pair.bundled) {
      // The ZIP may have been moved or replaced while the notice was open.
      const { mismatch } = await invoke<RuntimeStatus>('runtime_status', { larpExe: pair.selected })
      if (!sameCoreMismatch(state.coreMismatch, pair) || state.config.paths.larpExe !== pair.selected) return
      if (mismatch?.bundled !== pair.bundled || mismatch.selectedBuild !== pair.selectedBuild ||
          mismatch.launcherBuild !== pair.launcherBuild) {
        await refreshRuntimes()
        return
      }
      await changePath('larpExe', pair.bundled)
    }
  } finally {
    state.pairingBusy = false
    drawCoreMismatch()
  }
}

export { changePath, pickPath, refreshReady }
