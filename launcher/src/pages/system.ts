import { renderRunnerSetup, setupReport } from '../runner-settings'
import { backendText } from '../backend-text'
import { confirmAction } from '../confirm'
import { icons } from '../controls'
import { setNotice } from '../feedback'
import { applyPresetSettings, consoleProfileEdit } from '../graphics-presets'
import { t } from '../i18n'
import { saveConfig } from '../persistence'
import {
  compactGpuName,
  el,
  formatBytes,
  isBulkSetupFix,
  isBusyProcess,
  larpRootDir,
  runtimePercent,
  selectedRuntimes,
  settingValue,
  tx,
} from '../render'
import { state } from '../state'
import { updateCoreMismatch } from '../core-pairing'
import { type Package, type RuntimeStatus, type SetupCheck, type SetupOutcome, type SetupPreview } from '../types'
import { esc } from '../ui'
import { type Page, views } from '../views'
import { clearTrimUndo } from '../vram-fit'
import { confirmSetupPreview, renderSetupGuide, setupOutcomeText } from './setup-review'
import { nvProfileBody, nvProfileOutcome, type NvProfilePreview, type NvProfileOutcome } from './nvprofile-review'
import { invoke } from '@tauri-apps/api/core'
import { officialRuntimeOffer } from '../official-runtime'
import { renderExperimentalRuntimes } from '../experimental-runtime'

import './system.css'

function renderRuntimeBadgeHtml(status: string): string {
  if (state.runtimeLoading) return tx('Checking…')
  if (status === 'Verified') return tx('Verified')
  if (status === 'Downloading') return tx('Downloading')
  if (status === 'Installed') return tx('Needs repair')
  return tx('Not installed')
}

function runtimeDot(status: string): string {
  return status === 'Verified' ? 'ok' : status === 'Installed' ? 'warn' : status === 'Downloading' ? 'live' : 'hollow'
}

function renderRuntimeRow(pkg: Package): string {
  const id = esc(pkg.id)
  const offer = officialRuntimeOffer(pkg.id)
  const status = state.runtimeProgress?.id === pkg.id ? 'Downloading' : pkg.status
  const unavailable = !state.config.paths.larpExe || state.runtimeLoading
  return `
    <article class="runtime-row">
      <div class="runtime-info">
        <div class="runtime-title-line">
          <span class="dot ${runtimeDot(status)}" id="rt-dot-${id}"></span>
          <h3 class="runtime-title" id="package-${id}">${tx(pkg.title)}</h3>
        </div>
        ${pkg.detail && pkg.detail !== pkg.title ? `<p class="runtime-detail">${tx(pkg.detail)}</p>` : ''}
        ${offer ? '' : `<p class="runtime-files-note">${tx('This component is not offered for download in this build.')}</p>`}
        ${pkg.missing.length ? `<p class="runtime-files-note">${tx('Missing: {0}', pkg.missing.join(', '))}</p>` : ''}
        ${pkg.mismatched.length ? `<p class="runtime-files-note">${tx('SHA-256 differs: {0}', pkg.mismatched.join(', '))}</p>` : ''}
      </div>
      <div class="runtime-actions" role="group" aria-labelledby="package-${id}">
        <span class="component-status" id="badge-${id}" data-status="${esc(status)}">${renderRuntimeBadgeHtml(status)}</span>
        ${offer && pkg.status !== 'Verified' ? `<button type="button" class="btn sm ${pkg.status === 'Installed' ? 'primary' : ''}" data-runtime="${id}" data-unavailable="${unavailable}">
          ${pkg.status === 'Installed' ? tx('Repair') : icons.download + tx('Install')}
        </button>` : ''}
        <button type="button" class="btn sm ghost icon-only component-more" id="more-${id}" popovertarget="actions-${id}" aria-label="${tx('More actions for {0}', t(pkg.title))}">⋯</button>
        <div popover="auto" id="actions-${id}" class="component-menu" role="group" aria-labelledby="package-${id}">
          <button type="button" class="btn sm ghost" data-open-runtime-folder="${id}"${!larpRootDir() ? ' disabled' : ''}>${icons.folder}${tx('Open folder')}</button>
        </div>
      </div>
      <div class="runtime-progress-slot" id="progress-${id}" hidden role="status">
        <div class="runtime-progress-meta">
          <span id="progress-label-${id}"></span>
          <span id="progress-pct-${id}"></span>
        </div>
        <div class="progress-track indeterminate" id="progress-track-${id}">
          <div class="progress-fill" id="progress-fill-${id}"></div>
        </div>
      </div>
    </article>`
}

function renderRuntimes(): string {
  const root = larpRootDir()
  const plan = selectedRuntimes()
  const recommended = plan.recommended.filter(pkg => !!officialRuntimeOffer(pkg.id))
  const optional = plan.optional.filter(pkg => !!officialRuntimeOffer(pkg.id))
  const pending = recommended.filter(pkg => pkg.status !== 'Verified')
  const verified = recommended.length - pending.length
  const ready = !!root && state.runtimesChecked && !state.runtimeLoading
  return `<div id="runtime-section" class="runtimes-stack">
    <div class="card-head">
      <h2 class="card-title">${tx('Runtimes')}</h2>
      <button type="button" class="btn sm" id="verify-runtimes" data-action="refresh-runtimes"${!root || state.runtimeBusy || !!state.runtimeAuto?.active || state.runtimeLoading ? ' disabled' : ''}>${icons.shieldCheck}${tx('Verify all runtimes')}</button>
    </div>
    <p class="runtime-detail">${state.boot?.platform?.experimentalRuntimeImport === true
      ? tx('Install audited components individually. Automatic downloads are not available.')
      : tx('Install audited components individually. Automatic downloads and file import are not available.')}</p>
    ${recommended.length ? `<section aria-labelledby="recommended-heading">
      <div class="card-head">
        <h2 class="card-title" id="recommended-heading">${tx('Recommended for your GPU')}</h2>
        <span class="component-status" data-status="${!pending.length && ready ? 'Verified' : ''}">${state.runtimeLoading ? tx('Checking…') : tx('{0}/{1} Verified', verified, recommended.length)}</span>
      </div>
      ${recommended.map(renderRuntimeRow).join('')}
    </section>` : ''}
    ${optional.length ? `<section aria-labelledby="optional-heading">
      <div class="card-head"><h2 class="card-title" id="optional-heading">${tx('Optional')}</h2></div>
      ${optional.map(renderRuntimeRow).join('')}
    </section>` : ''}
    ${!state.packages.length ? `<div class="empty-state">${state.runtimeLoading ? tx('Verifying local runtime SHA-256 digests…')
      : root ? tx('No components found. Recheck all to try again.') : tx('Check the VODKA core in Settings → Launcher → Folders first.')}</div>` : ''}
    ${state.boot?.platform?.experimentalRuntimeImport === true ? renderExperimentalRuntimes() : ''}
    ${root ? `<div class="runtimes-dir">
      <bdi dir="ltr" class="runtimes-dir-text" title="${esc(root)}">${esc(root)}</bdi>
      <button type="button" class="btn sm icon-only ghost" data-action="copy-runtime-dir" title="${tx('Copy runtime folder path')}" aria-label="${tx('Copy runtime folder path')}">${icons.copy}</button>
      <button type="button" class="btn sm" data-open-runtime-folder="">${icons.folder}${tx('Open folder')}</button>
    </div>` : ''}
  </div>`
}

// Use a native popover for Escape, focus order and outside clicks. Position it
// against the trigger without depending on CSS anchor support in the webview.
function wireComponentMenus(): void {
  for (const button of document.querySelectorAll<HTMLButtonElement>('.component-more')) {
    const menu = button.popoverTargetElement as HTMLElement
    menu.addEventListener('toggle', () => {
      if (!menu.matches(':popover-open')) return
      const canvas = el('canvas')
      const close = () => { if (menu.isConnected) menu.hidePopover() }
      canvas?.addEventListener('scroll', close, { once: true })
      menu.addEventListener('beforetoggle', () => canvas?.removeEventListener('scroll', close), { once: true })
      const rect = button.getBoundingClientRect()
      const x = document.dir === 'rtl' ? rect.left : rect.right - menu.offsetWidth
      menu.style.left = Math.max(4, Math.min(x, innerWidth - menu.offsetWidth - 4)) + 'px'
      menu.style.top = (rect.bottom + menu.offsetHeight + 4 <= innerHeight
        ? rect.bottom + 4 : Math.max(4, rect.top - menu.offsetHeight - 4)) + 'px'
    })
    menu.addEventListener('click', event => {
      if ((event.target as Element).closest('button')) {
        menu.hidePopover()
        button.focus({ preventScroll: true })
      }
    })
  }
}

function drawRuntimeProgress(): void {
  if (state.tab === 'Settings') {
    for (const slot of document.querySelectorAll<HTMLElement>('[data-runtime-percent]')) {
      const percent = runtimePercent(slot.dataset.runtimePercent!)
      if (slot.textContent !== percent) slot.textContent = percent
    }
    return
  }
  const verify = el<HTMLButtonElement>('verify-runtimes')
  if (verify) verify.disabled = state.runtimeBusy || !!state.runtimeAuto?.active || state.runtimeLoading || !larpRootDir()
  // Experimental files occupy separate rows and have their own staged state.
  // Reuse this exact progress presentation, but never read their legacy install
  // inventory as proof that a staged component is loaded or functioning.
  const rows = [
    ...state.packages.map(pkg => ({ id: pkg.id, domId: pkg.id, status: pkg.status, experimental: false })),
    ...(state.experimentalImports ?? []).map(row => ({
      id: row.id, domId: 'experimental-' + row.id, status: '', experimental: true,
    })),
  ]
  for (const pkg of rows) {
    const slot = el('progress-' + pkg.domId)
    const badge = el('badge-' + pkg.domId)
    const dot = el('rt-dot-' + pkg.domId)
    if (!slot || !badge) continue

    const update = state.runtimeProgress
    const action = badge.parentElement?.querySelector<HTMLButtonElement>(pkg.experimental
      ? ':scope > [data-action="download-experimental-runtime"]' : ':scope > [data-runtime]')
    if (action) action.hidden = pkg.status === 'Verified' || (update?.id === pkg.id)
    if (update?.id === pkg.id && (!pkg.experimental || state.experimentalImportPending && state.runtimeBusy)) {
      slot.hidden = false
      badge.dataset.status = 'Downloading'
      badge.innerHTML = pkg.experimental ? tx('Downloading') : renderRuntimeBadgeHtml('Downloading')
      if (dot) dot.className = 'dot live'

      const labelEl = el('progress-label-' + pkg.domId)
      const pctEl = el('progress-pct-' + pkg.domId)
      const track = el('progress-track-' + pkg.domId)
      const fill = el('progress-fill-' + pkg.domId)

      const sizeText = update.total
        ? `${formatBytes(update.bytes)} / ${formatBytes(update.total)}`
        : update.bytes > 0
          ? formatBytes(update.bytes)
          : ''
      const message = backendText(update.message)
      if (labelEl) labelEl.textContent = sizeText ? `${message} · ${sizeText}` : message

      const hasTotal = update.total != null && update.total > 0
      const pct = hasTotal ? Math.min(100, Math.round((Math.min(update.bytes, update.total!) / update.total!) * 100)) : null
      if (pctEl) pctEl.textContent = pct != null ? `${pct}%` : '…'
      if (track && fill) {
        track.classList.toggle('indeterminate', !hasTotal)
        fill.style.width = pct != null ? `${pct}%` : '34%'
      }
    } else {
      slot.hidden = true
      // Experimental idle labels are computed by their staged/status renderer.
      if (pkg.experimental) continue
      badge.dataset.status = pkg.status
      badge.innerHTML = renderRuntimeBadgeHtml(pkg.status)
      if (dot) {
        dot.className = 'dot ' + runtimeDot(pkg.status)
      }
    }
  }
}

async function refreshRuntimes(rerender = true): Promise<void> {
  const firstCheck = !state.runtimesChecked
  const previousMismatch = state.coreMismatch
  const request = ++state.runtimeRequest
  state.runtimeLoading = true
  if (rerender && state.tab === 'System') views.renderPane()
  try {
    const next = await invoke<RuntimeStatus>('runtime_status', { larpExe: state.config.paths.larpExe })
    if (request === state.runtimeRequest) {
      state.packages = next.packages
      if (next.mismatch || state.coreMismatch) updateCoreMismatch(next.mismatch)
      state.runtimesChecked = true
    }
  } catch (error) {
    if (request === state.runtimeRequest && rerender) setNotice(error, true)
  } finally {
    if (request === state.runtimeRequest) {
      state.runtimeLoading = false
      if ((firstCheck || previousMismatch !== state.coreMismatch) && state.runtimesChecked) state.runtimeAuto?.changed()
      else state.runtimeAuto?.settled()
      if (state.tab === 'System') views.renderPane()
      else if (state.tab === 'Play') {
        views.updateQuickGraphics()
        views.updateFactsBar()
      } else if (state.tab === 'Settings' && (state.settingsTab === 'graphics' ||
        state.search || state.changedOnly || (state.settingsTab === 'controls' && state.config.launch.dsInput === 'sdl'))) {
        views.drawSettingsTabContent()
        views.updateChrome()
      } else {
        views.updateChrome()
      }
    }
  }
}

export function finishRuntimeInstall(): void {
  state.runtimeBusy = false
  state.runtimeProgress = undefined
  if (state.tab === 'System') views.renderPane()
  else if (state.tab === 'Play') {
    views.updateQuickGraphics()
    views.updateFactsBar()
  } else if (state.tab === 'Settings') views.refreshSettingsViewPreservingFocus()
  views.updateChrome()
  state.runtimeAuto?.settled()
}

async function installRuntimeIds(ids: string[], trigger?: import('../runtime-auto').RuntimeTrigger, batch?: number): Promise<void> {
  const larpExe = state.config.paths.larpExe
  if (state.runtimeBusy || state.setupBusy || state.updateInstalling || state.process?.active ||
      (state.starting && !trigger) || !larpExe || !ids.length) return
  if (!trigger) {
    if (state.runtimeAuto?.active) return
    state.runtimeAuto?.retry(ids)
    state.runtimeBusy = true
    setNotice()
  }
  const request = ++state.runtimeRequest
  state.runtimeLoading = false
  try {
    if (!trigger && ids.length > 1) batch = await invoke<number>('begin_runtime_batch', { automatic: false })
    for (const id of ids) {
      // An edit can switch providers or disable an opt-in while the previous DLL downloads.
      if (request !== state.runtimeRequest || larpExe !== state.config.paths.larpExe ||
          state.process?.active || state.setupBusy || state.updateInstalling) return
      if (trigger && state.runtimeAuto?.canceling) return
      if (trigger && (!state.config.launch.autoRuntimes || !selectedRuntimes().pending.some(pkg => pkg.id === id && pkg.status === 'Missing')
          || (id === 'fsr' && state.config.linux?.fsr))) continue
      const title = state.packages.find(pkg => pkg.id === id)?.title ?? id
      state.runtimeProgress = { id, message: t('Installing {0}…', t(title)), bytes: 0, total: null }
      if (state.tab === 'Settings' && (state.settingsTab === 'graphics' || state.search || state.changedOnly)) {
        views.refreshSettingsViewPreservingFocus()
      } else views.updateChrome()
      drawRuntimeProgress()
      const packages = await invoke<Package[]>('install_runtimes', { larpExe, id, automatic: !!trigger, batch })
      if (request !== state.runtimeRequest || larpExe !== state.config.paths.larpExe) return
      state.packages = packages
      state.runtimesChecked = true
      state.runtimeAuto?.settled()
    }
    if (!trigger) setNotice(t('Runtime installation complete.'))
  } catch (error) {
    if (trigger) throw error
    if (request === state.runtimeRequest) await refreshRuntimes(false)
    setNotice(error, true)
  } finally {
    if (!trigger) finishRuntimeInstall()
  }
}

async function runRuntimeAction(act: string, _id?: string): Promise<void> {
  if (state.runtimeBusy || state.runtimeAuto?.active || state.setupBusy || state.updateInstalling || isBusyProcess() || !state.config.paths.larpExe) return
  const offer = officialRuntimeOffer(act)
  if (!offer) {
    setNotice(t(act === 'all' || act === 'import'
      ? state.boot?.platform?.experimentalRuntimeImport === true
        ? 'Install audited components individually. Automatic downloads are not available.'
        : 'Install audited components individually. Automatic downloads and file import are not available.'
      : 'This component is not offered for download in this build.'), true)
    return
  }

  // Each explicit click reviews the fixed vendor terms; no batch or automatic
  // path enters here, and the IPC only accepts the exact audited package ID.
  const larpExe = state.config.paths.larpExe
  const reviewedRequest = state.runtimeRequest
  const body = act === 'dlss' ? `
    <p>${tx('Review the NVIDIA RTX SDKs License before continuing.')}</p>
    <button type="button" class="link-btn" data-link="dlss-license">${tx('Read the NVIDIA RTX SDKs License')}</button>
    <p role="alert"></p>
    <p>${tx('Download the official DLSS Super Resolution runtime (about 56 MiB), verify its checksums and install it beside this Rebirth core only:')}</p>` : `
    <p>${tx('Review the official license terms before continuing.')}</p>
    ${offer.links.map(([alias, name]) => `<p><button type="button" class="link-btn" data-link="${esc(alias)}">${alias === 'streamline-release'
      ? tx('Read the official release and SDK notices') : tx('Read license: {0}', name)}</button></p>`).join('')}
    <p role="alert"></p>
    ${act === 'streamline' ? `<p>${tx('Review the accompanying DLSS, Reflex and third-party SDK licenses.')}</p>` : ''}
    <p>${tx('Download the official runtime (about {0} MB), verify its pinned checksums and install it beside this Rebirth core only:', offer.sizeMB)}</p>`
  const accepted = await confirmAction(offer.product, body + `<p><bdi dir="ltr">${esc(larpExe)}</bdi></p>`, t('Accept license and install'))
  if (!accepted) return
  if (larpExe !== state.config.paths.larpExe || reviewedRequest !== state.runtimeRequest ||
      state.runtimeBusy || state.runtimeAuto?.active || state.setupBusy || state.updateInstalling || isBusyProcess()) {
    setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
    return
  }

  state.runtimeBusy = true
  const request = ++state.runtimeRequest
  state.runtimeLoading = false
  state.runtimeProgress = { id: act, message: t('Installing {0}…', t(state.packages.find(p => p.id === act)?.title ?? offer.product)), bytes: 0, total: null }
  setNotice()
  try {
    if (state.tab === 'Settings' && (state.settingsTab === 'graphics' || state.search || state.changedOnly)) {
      views.refreshSettingsViewPreservingFocus()
    } else views.updateChrome()
    drawRuntimeProgress()
    const packages = act === 'dlss'
      ? await invoke<Package[]>('install_dlss_sr', { larpExe, licenseAccepted: true })
      : await invoke<Package[]>('install_official_runtime', { larpExe, runtimeId: act, licenseAccepted: true })
    if (request !== state.runtimeRequest || larpExe !== state.config.paths.larpExe) return
    state.packages = packages
    state.runtimesChecked = true
    setNotice(t('Runtime installation complete.'))
  } catch (error) {
    if (request === state.runtimeRequest && larpExe === state.config.paths.larpExe) {
      await refreshRuntimes(false)
      setNotice(error, true)
    }
  } finally {
    finishRuntimeInstall()
  }
}

async function openRuntimeFolder(pkgId: string): Promise<void> {
  if (!larpRootDir()) return
  await invoke<void>('open_runtime_folder', { larpExe: state.config.paths.larpExe, id: pkgId || null })
}

/** Mirrors `pcsetup::recommended_preset` (Rust): console and texture detail by VRAM. */
function recommendedPreset(): { console: string; texture: string } | null {
  const gb = (state.hardware?.vramBytes ?? 0) / 2 ** 30
  if (gb <= 0) return null
  if (gb < 7) return { console: 'series-s', texture: '2 levels down' }
  if (gb < 11) return { console: 'series-s', texture: 'default' }
  return null
}

async function refreshPcChecks(coreChanged = false): Promise<void> {
  if (coreChanged) {
    state.setupRevision++
    state.setupChecks = []
    state.setupResults = {}
  }
  if (state.setupLoading) {
    if (coreChanged) state.recheckCore = true
    return
  }
  state.setupLoading = true
  if (state.tab === 'System') views.renderPane()
  try {
    const revision = state.setupRevision
    const snapshot = JSON.stringify(state.config)
    const checks = await invoke<SetupCheck[]>('pc_checks', {
      config: state.config,
      console: state.config.launch.console,
      texture: settingValue('texture_detail'),
    })
    if (snapshot === JSON.stringify(state.config) && revision === state.setupRevision) {
      state.setupChecks = checks
      if (state.config.linux) setupReport.current = undefined
    }
  } catch (error) {
    setNotice(error, true)
  } finally {
    state.setupLoading = false
    if (state.recheckCore) {
      state.recheckCore = false
      await refreshPcChecks()
    }
    if (state.tab === 'System') views.renderPane()
    else views.updateChrome()
    updateSetupBadge()
  }
}

function updateSetupBadge(): void {
  const badge = el('nav-badge-setup')
  if (!badge) return
  const problems = state.setupChecks.filter(c => c.status === 'bad' || c.status === 'warn').length
  badge.hidden = problems === 0
  badge.textContent = String(problems)
}

async function applySetupFix(id: string): Promise<boolean> {
  // These actions are an explicit user click, not an OS or driver repair.
  if (!['preset', 'driver', 'shader-folder'].includes(id)) {
    state.setupResults[id] = t('Status unavailable')
    return false
  }
  if (state.setupBusy || state.setupLoading || state.updateInstalling || state.editingProfile || state.runtimeBusy || state.starting || state.process?.active) {
    state.setupResults[id] = t('Stop the game or shader preparation before changing PC settings.')
    return false
  }
  delete state.setupResults[id]
  state.setupBusy = id
  if (state.tab === 'System') views.renderPane()
  try {
    if (id === 'preset') {
      const preset = recommendedPreset()
      if (!preset) { state.setupResults[id] = t('Status unavailable'); return false }
      {
        const { launch, settings } = consoleProfileEdit(preset.console)
        const previousConsole = state.config.launch.console
        const changedConsole = previousConsole !== preset.console
        if (changedConsole) {
          Object.assign(state.config.launch, launch)
          try {
            await saveConfig()
          } catch (error) {
            state.config.launch.console = previousConsole
            throw error
          }
        }
        if (preset.texture !== 'default' && settingValue('texture_detail') !== preset.texture) {
          settings.texture_detail = preset.texture
        }
        // The queue reports failures through the same marker as flushPendingWrites.
        // A resolved queue alone doesn't mean settings.ini was written.
        const previousFailure = state.lastSaveFailure
        await applyPresetSettings(settings, t('Recommended settings'))
        const failure = state.lastSaveFailure
        if (failure && failure !== previousFailure) {
          if (changedConsole && state.config.launch.console === preset.console) {
            state.config.launch.console = previousConsole
            await saveConfig()
          }
          throw failure.error
        }
        clearTrimUndo()
      }
      state.setupResults[id] = t('Recommended settings applied.')
    } else if (id === 'shader-folder') {
      // Only the setting changes. The old folder may be a mod someone still wants.
      delete state.setupResults[id]
      const larpExe = state.config.paths.larpExe
      const shaderReplace = state.config.paths.shaderReplace
      const profile = state.config.activeProfile
      const revision = state.updateRevision
      const setupRevision = state.setupRevision
      const stillCurrent = () => state.config.paths.larpExe === larpExe && state.config.paths.shaderReplace === shaderReplace &&
        state.config.activeProfile === profile && state.updateRevision === revision && state.setupRevision === setupRevision &&
        state.setupBusy === id && !state.updateInstalling && !state.editingProfile && !state.runtimeBusy && !state.starting && !state.process?.active
      await invoke<void>('check_bundled_shaders', { larpExe })
      if (!stillCurrent()) {
        state.setupResults[id] = t('Something changed since the preview, so nothing was changed. Review it again.')
        return false
      }
      if (!await views.changePath('shaderReplace', '', stillCurrent)) {
        state.setupResults[id] = t('The shader folder setting was not changed. {0}', state.notice?.text ?? '')
        return false
      }
      state.setupResults[id] = t('VODKA now uses its bundled shaders. The old folder was kept.')
    } else if (id === 'driver') {
      // Open the fixed vendor page; do not download or install the driver.
      await invoke<void>('open_link', { name: 'nvidia-driver' })
    }
    return true
  } catch (error) {
    state.setupResults[id] = String(error)
    return false
  } finally {
    state.setupBusy = null
    state.runtimeAuto?.settled()
    // An import button mounted during the PC fix was disabled by the shared lock.
    if (state.tab === 'Saves') views.renderPane()
    else if (state.tab !== 'System') views.updateChrome()
  }
}

/**
 * Previews a reviewed change (`pagefile`, `dxr`) or its restore, applies it
 * only after an explicit Apply, and reports the outcome. A canceled Windows
 * prompt is reported neutrally.
 */
async function reviewSetupChange(id: string, restore: boolean): Promise<void> {
  if (state.setupBusy || state.setupLoading || state.runtimeBusy || state.starting) return
  const revision = state.setupRevision
  const config = JSON.stringify(state.config)
  let preview: SetupPreview
  state.setupBusy = id
  if (state.tab === 'System') views.renderPane()
  try {
    preview = await invoke<SetupPreview>('pc_setup_preview', { config: state.config, id, restore })
  } catch (error) {
    state.setupResults[id] = String(error)
    setNotice(backendText(String(error)), true)
    return
  } finally {
    state.setupBusy = null
    state.runtimeAuto?.settled()
    if (state.tab === 'System') views.renderPane()
  }
  if (!await confirmSetupPreview(id, preview)) {
    el(`setup-${restore ? 'restore' : 'review'}-${id}`)?.focus({ preventScroll: true })
    return
  }
  // Settings or the selected core changed while the dialog was open.
  if (revision !== state.setupRevision || config !== JSON.stringify(state.config) || state.setupBusy) {
    setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
    return
  }
  state.setupBusy = id
  if (state.tab === 'System') views.renderPane()
  let message: { text: string, error: boolean }
  try {
    if (id === 'dxr') {
      await state.runtimeAuto?.stop()
      if (revision !== state.setupRevision || config !== JSON.stringify(state.config)) {
        setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
        return
      }
    }
    const result = await invoke<SetupOutcome>('pc_setup_apply', { config: state.config, id, restore, token: preview.token })
    message = setupOutcomeText(id, restore, result)
  } catch (error) {
    message = { text: backendText(String(error)), error: true }
  } finally {
    state.setupBusy = null
    state.runtimeAuto?.settled()
    if (state.tab === 'System') views.renderPane()
  }
  state.setupResults[id] = message.text
  await refreshPcChecks()
  setNotice(message.text, message.error)
}

/** Manual review, never a Health scan or bulk fix. */
async function reviewNvProfile(): Promise<void> {
  const id = 'nvprofile'
  const blocked = () => !!(state.setupBusy || state.setupLoading || state.runtimeBusy || state.starting ||
    state.updateInstalling || state.editingProfile || isBusyProcess())
  if (blocked() || !state.config.paths.larpExe) return
  const core = state.config.paths.larpExe
  const revision = state.setupRevision
  const updateRevision = state.updateRevision
  const stillCurrent = () => core === state.config.paths.larpExe && revision === state.setupRevision &&
    updateRevision === state.updateRevision && !blocked()
  const busy = (value: string | null) => {
    state.setupBusy = value
    if (!value) state.runtimeAuto?.settled()
    if (state.tab === 'System') views.renderPane()
    else views.updateChrome()
  }
  let preview: NvProfilePreview
  busy(id)
  try {
    preview = await invoke<NvProfilePreview>('nv_profile_preview', {})
  } catch (error) {
    state.setupResults[id] = String(error)
    setNotice(backendText(String(error)), true)
    return
  } finally {
    busy(null)
  }
  if (!stillCurrent()) {
    setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
    return
  }
  if (!preview.needsChange) {
    const message = t('The NVIDIA shader heap profile is already set. No change was needed.')
    state.setupResults[id] = message
    if (state.tab === 'System') views.renderPane()
    setNotice(message)
    return
  }
  if (!await confirmAction(t('Apply NVIDIA profile'), nvProfileBody(preview), t('Apply NVIDIA profile'))) return
  if (!stillCurrent()) {
    setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
    return
  }
  busy(id)
  try {
    const outcome = await invoke<NvProfileOutcome>('nv_profile_apply', { token: preview.token, acceptedRisk: true })
    const message = nvProfileOutcome(outcome)
    state.setupResults[id] = message.text
    setNotice(message.text, message.error)
  } catch (error) {
    state.setupResults[id] = String(error)
    setNotice(backendText(String(error)), true)
  } finally {
    busy(null)
  }
}
async function applyAllSetupFixes(): Promise<void> {
  const fixable = state.setupChecks.filter(isBulkSetupFix)
  if (!fixable.length) return
  const errors: string[] = []
  for (const check of fixable) {
    if (!await applySetupFix(check.id)) errors.push(backendText(state.setupResults[check.id]))
  }
  await refreshPcChecks()
  if (errors.length) {
    setNotice(errors.join('\n'), true)
    return
  }
  const reboot = fixable.some(c => c.reboot)
  setNotice(reboot ? t('Recommended fixes applied. Restart Windows so the pagefile / GPU scheduling changes take effect.') : t('Recommended fixes applied.'))
}

function renderHardware(): string {
  const hw = state.hardware
  const unknown = state.hardwarePending ? t('Detecting…') : t('Not reported')
  const driver = state.setupChecks.find(check => check.id === 'driver')
  // Older backends expose only the NVIDIA setup check with its recommendation.
  const version = hw?.driverVersion || driver?.detail.match(/^Version (\d+(?:\.\d+)*)\.(?: |$)/)?.[1]
  const facts = [
    [t('Graphics'), compactGpuName(hw?.gpu)],
    [t('VRAM'), hw?.vramBytes ? t('{0} GB', Math.round(hw.vramBytes / 2 ** 30)) : unknown],
    [t('Driver'), version || (driver?.detail ? backendText(driver.detail) : state.setupLoading ? t('Checking…') : t('Not reported'))],
    [t('CPU'), hw?.logicalCores ? t('{0} threads', hw.logicalCores) : unknown],
    [t('OS'), hw?.os || unknown],
  ]
  return `<dl class="system-hardware">${facts.map(([label, value]) =>
    `<div><dt>${esc(label)}</dt><dd><bdi>${esc(value)}</bdi></dd></div>`).join('')}</dl>`
}

function renderSetupRow(check: SetupCheck): string {
  const dot = check.status === 'ok' ? 'ok' : check.status === 'info' ? 'hollow' : 'warn'
  const busy = state.setupBusy === check.id
  const result = state.setupResults[check.id]
  const flags = [check.admin ? t('Admin') : '', check.reboot ? t('Restart') : ''].filter(Boolean)
  const locked = state.setupBusy || state.setupLoading || state.runtimeBusy || state.starting || state.process?.active || state.updateInstalling || state.editingProfile ? ' disabled' : ''
  const id = esc(check.id)
  // NVIDIA's explicit review is neither a generic fix nor a bulk operation.
  const review = check.id === 'nvprofile' && state.config.paths.larpExe ? 'Apply NVIDIA profile' : check.review
  const actions = [
    check.fix ? `<button type="button" class="btn sm ${check.status === 'bad' ? 'primary' : ''}" data-action="setup-fix" data-fix="${id}"${locked}>
          ${busy ? icons.refresh : ''}<span>${busy ? tx('Applying…') : tx(check.fix)}</span>
        </button>` : '',
    review ? `<button type="button" class="btn sm ${check.status === 'bad' ? 'primary' : ''}" id="setup-review-${id}" data-action="setup-review" data-fix="${id}"${locked}>
          ${busy ? icons.refresh : icons.search}<span>${busy ? tx('Checking…') : tx(review)}</span>
        </button>` : '',
    check.restore ? `<button type="button" class="btn sm ghost" id="setup-restore-${id}" data-action="setup-restore" data-fix="${id}"${locked}>
          ${icons.revert}<span>${tx('Restore previous')}</span>
        </button>` : '',
  ].filter(Boolean)
  return `
    <article class="runtime-row setup-row" data-status="${esc(check.status)}">
      <div class="runtime-info">
        <div class="runtime-title-line">
          <span class="dot ${dot}"></span>
          <h3 class="runtime-title">${tx(check.title)}</h3>
          ${check.status === 'bad' ? `<span class="runtime-tag setup-tag-bad">${tx('Fix needed')}</span>` : ''}
          ${check.status === 'info' ? `<span class="runtime-tag">${tx('Info')}</span>` : ''}
          ${check.pendingRestart ? `<span class="runtime-tag setup-tag-restart">${tx('Restart needed')}</span>` : ''}
        </div>
        ${check.detail && check.detail !== check.title ? `<p class="runtime-detail">${esc(backendText(check.detail))}</p>` : ''}
        ${result ? `<p class="runtime-files-note">${esc(backendText(result))}</p>` : ''}
        ${renderSetupGuide(check)}
      </div>
      ${actions.length ? `<div class="runtime-actions" role="group" aria-label="${tx(check.title)}">
        ${check.fix || check.review ? flags.map(flag => `<span class="runtime-tag">${esc(flag)}</span>`).join('') : ''}
        ${actions.join('')}
      </div>` : ''}
    </article>`
}

function renderSetup(): string {
  const fixable = state.setupChecks.filter(isBulkSetupFix)
  const recommendations = state.setupChecks.filter(check => check.id !== 'setup' || !state.boot?.platform?.runnerChoices.length)
  const passed = recommendations.filter(check => check.status === 'ok')
  const remaining = ['bad', 'warn', 'info'].flatMap(status => recommendations.filter(check => check.status === status))
  return `
    <div class="runtimes-stack system-page">
      <div class="page-head">
        <div><h1 id="health-title"></h1><p id="health-note"></p></div>
        <button type="button" class="btn" id="setup-recheck" data-action="setup-recheck">${icons.refresh}<span>${tx('Recheck all')}</span></button>
      </div>
      ${renderHardware()}
      <div class="page-cols"><div class="page-main">
      <div id="play-facts" hidden></div>
      ${state.boot?.platform?.runnerChoices.length ? renderRunnerSetup() : ''}
      <section aria-labelledby="recommendations-heading">
        <div class="card-head">
          <h2 class="card-title" id="recommendations-heading">${tx('PC recommendations')}</h2>
          ${state.setupLoading ? `<span class="runtime-detail" role="status">${tx('Checking…')}</span>` : ''}
          ${fixable.length > 1 ? `<button type="button" class="btn sm" id="setup-apply-all" data-action="setup-apply-all"${state.setupBusy || state.setupLoading || state.runtimeBusy ? ' disabled' : ''}>
            ${icons.check}<span>${tx('Apply all recommended ({0})', fixable.length)}</span>
          </button>` : ''}
        </div>
        ${remaining.map(renderSetupRow).join('')}
        ${!state.setupChecks.length && !state.setupLoading ? `<p class="runtime-detail">${tx('No PC checks available.')}</p>` : ''}
        ${passed.length ? `<details id="passed-checks"${state.passedChecksOpen ? ' open' : ''}>
          <summary>${icons.check}${passed.length === 1 ? tx('1 check passed') : tx('{0} checks passed', passed.length)}
            <span class="checks-show">${tx('Show')}</span><span class="checks-hide">${tx('Hide')}</span>
          </summary>
          ${passed.map(renderSetupRow).join('')}
        </details>` : ''}
      </section>
      </div>
      <aside class="side-card">
        <h2>${tx('Need help?')}</h2>
        <p>${tx('Copy diagnostics and paste them in the VODKA community. Personal paths are removed.')}</p>
        <button type="button" class="btn" data-action="copy-diagnostics">${icons.copy}<span>${tx('Copy diagnostics')}</span></button>
        <button type="button" class="btn ghost" data-action="open-logs">${icons.folder}<span>${tx('Open Logs Folder')}</span></button>
      </aside></div>
      ${renderRuntimes()}
    </div>`
}

const systemPage: Page = {
  render: renderSetup,
  restoreFocus: true,
  mounted() {
    const checks = el<HTMLDetailsElement>('passed-checks')
    if (checks) checks.ontoggle = () => {
      if (checks.isConnected) state.passedChecksOpen = checks.open
    }
    wireComponentMenus()
    drawRuntimeProgress()
  },
}

async function runSetupAction(name: string, triggerBtn?: HTMLButtonElement): Promise<void> {
  if (state.setupBusy || state.updateInstalling || state.runtimeBusy || state.starting) return
  switch (name) {
    case 'setup-recheck':
      if (state.setupLoading || state.runtimeLoading || state.runtimeBusy) return
      for (const check of state.setupChecks) delete state.setupResults[check.id]
      await Promise.all([refreshPcChecks(), state.runtimeAuto?.active ? undefined : refreshRuntimes()])
      break
    case 'setup-pagefile':
      // The 1455 notice opens the same reviewed preview as the System row.
      if (state.setupChecks.some(c => c.id === 'pagefile' && c.review)) await reviewSetupChange('pagefile', false)
      break
    case 'setup-review':
    case 'setup-restore': {
      const id = triggerBtn?.dataset.fix ?? ''
      if (id === 'nvprofile' && name === 'setup-review' && state.setupChecks.some(c => c.id === 'nvprofile')) {
        await reviewNvProfile()
      } else if (id === 'pagefile' || id === 'dxr') await reviewSetupChange(id, name === 'setup-restore')
      break
    }
    case 'setup-shader-folder':
    case 'setup-fix': {
      // Notices offer the shader folder fix without a row of their own.
      const id = name === 'setup-shader-folder' ? 'shader-folder' : triggerBtn?.dataset.fix ?? ''
      if (id === 'shader-folder' || (id === 'preset' || id === 'driver') && state.setupChecks.some(check => check.id === id && check.fix)) {
        const ok = await applySetupFix(id)
        await refreshPcChecks()
        if (state.setupResults[id] && (!ok || id === 'shader-folder' || state.setupChecks.some(c => c.id === id && c.status === 'ok'))) {
          setNotice(state.setupResults[id], !ok)
        }
      }
      break
    }
    case 'setup-apply-all':
      await applyAllSetupFixes()
      break
  }
}

export {
  drawRuntimeProgress,
  installRuntimeIds,
  openRuntimeFolder,
  refreshPcChecks,
  refreshRuntimes,
  reviewSetupChange,
  runRuntimeAction,
  runSetupAction,
  systemPage,
  updateSetupBadge,
}
