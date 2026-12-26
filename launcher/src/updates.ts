import { backendText } from './backend-text'
import { icons } from './controls'
import { closeDropdown, dropdownTarget, syncDropdowns } from './dropdown'
import { setNotice } from './feedback'
import { t } from './i18n'
import { flushPendingWrites } from './pages/settings'
import { el, formatBytes, isBusyProcess, tx } from './render'
import { state } from './state'
import { type UpdateInfo } from './types'
import { esc } from './ui'
import { views } from './views'
import { invoke } from '@tauri-apps/api/core'

const laterKey = 'vodka.updateLater'

function dismissUpdate(): void {
  const version = state.updateInfo?.latestVersion
  if (!version) return
  state.dismissedVersion = version
  try { localStorage.setItem(laterKey, version) } catch { /* session only */ }
  drawUpdateUi()
  el('rail-update-btn')?.focus({ preventScroll: true })
}

function updateBusy(): boolean {
  return state.editingProfile || isBusyProcess() || state.runtimeBusy || state.modsBusy ||
    !!state.setupBusy || state.updateInstalling || !!state.experimentalImportPending || !!state.experimentalActivationPending || !!state.runtimeAuto?.active
}

function updateCheckConfigured(): boolean {
  return state.boot?.platform?.updateMode === 'automatic' && state.boot.platform.updateConfigured === true
}

function updateInstallationReady(): boolean {
  return updateCheckConfigured() && state.boot.platform?.updateInstallReady === true
}

/** The native verifier supplies both fields only after authenticating a stable release. */
function hasSignedUpdateMetadata(info: UpdateInfo | null | undefined): info is UpdateInfo & { tag: string; manifestSha256: string } {
  return !!info && typeof info.latestVersion === 'string' && /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(info.latestVersion) &&
    info.tag === 'v' + info.latestVersion && typeof info.manifestSha256 === 'string' &&
    /^[a-f0-9]{64}$/i.test(info.manifestSha256) && typeof info.notes === 'string' &&
    typeof info.releaseName === 'string' && typeof info.updateAvailable === 'boolean'
}

type UpdateIdentity = { tag: string; manifestSha256: string }

function currentUpdateCandidate(reviewed: UpdateInfo | undefined, identity: UpdateIdentity | undefined): boolean {
  const candidate = state.updateInfo
  return updateInstallationReady() && !state.updateChecking && candidate === reviewed &&
    hasSignedUpdateMetadata(candidate) && candidate.currentVersion === state.boot.appVersion &&
    candidate.updateAvailable && identity !== undefined && candidate.tag === identity.tag &&
    candidate.manifestSha256 === identity.manifestSha256
}

function releaseSummary(info: UpdateInfo): string {
  const lines = info.notes.split(/\r?\n/).map(line => line.trim())
  const first = lines.find(line => line && !line.startsWith('#') && !line.startsWith('<!--'))
  return (first ?? info.releaseName).replace(/^[-*+]\s+/, '').replace(/\[([^\]]+)\]\([^)]+\)/g, '$1').replace(/[*\x60]/g, '')
}

function updateMenu(): string {
  return `<button type="button" class="rail-update-btn" id="rail-update-btn" popovertarget="update-menu"
      aria-label="${tx('Vodka Rebirth version')}"></button>
    <div class="action-menu" popover id="update-menu" role="group" aria-label="${tx('Vodka Rebirth updates')}">
      <p>${tx('Installed v{0}', state.boot.appVersion)}</p>
      ${updateCheckConfigured() ? `
      <button type="button" data-action="review-update" id="menu-update" hidden></button>
      <button type="button" data-action="check-update" id="menu-check">${icons.refresh}${tx('Check for updates')}</button>
      <button type="button" data-action="previous-versions" id="menu-versions">${icons.revert}${tx('Other versions')}</button>
      <p role="status" id="update-result" hidden></p>` : `
      <p role="status" id="update-result">${tx('Signed update checks are not configured in this build.')}</p>`}
      <button type="button" data-action="open-link" data-link="releases">${icons.download}${tx('Open releases')}</button>
    </div>`
}

export function positionUpdateMenu(): void {
  const menu = el('update-menu')
  const trigger = el('rail-update-btn')
  if (!menu?.matches(':popover-open') || !trigger) return
  const anchor = trigger.getBoundingClientRect()
  const { width, height } = menu.getBoundingClientRect()
  const margin = 12
  const gap = 6
  const left = document.documentElement.dir === 'rtl' ? anchor.right - width : anchor.left
  const above = anchor.top - height - gap
  const below = anchor.bottom + gap
  const top = above >= margin || anchor.top > window.innerHeight - anchor.bottom ? above : below
  menu.style.left = Math.max(margin, Math.min(left, window.innerWidth - width - margin)) + 'px'
  menu.style.top = Math.max(margin, Math.min(top, window.innerHeight - height - margin)) + 'px'
}

function drawUpdateUi(): void {
  const close = document.querySelector<HTMLButtonElement>('[data-action="win-close"]')
  if (close) close.disabled = updateLocksClose()
  const info = state.updateInfo
  const canInstall = updateInstallationReady()
  const available = updateCheckConfigured() && hasSignedUpdateMetadata(info) && info.currentVersion === state.boot.appVersion && info.updateAvailable ? info : null
  const version = state.boot.appVersion
  const rail = el<HTMLButtonElement>('rail-update-btn')
  if (rail) {
    rail.disabled = state.updateInstalling
    rail.classList.toggle('has-update', !!available && !state.updateInstalling)
    const label = state.updateInstalling ? t('Updating…') : state.updateChecking ? t('Checking…')
      : available ? t(canInstall ? 'Update v{0}' : 'Release v{0}', available.latestVersion) : updateCheckConfigured() ? t('Check for updates') : t('Updates')
    rail.innerHTML = `<bdi dir="ltr" class="rail-update-ver">v${esc(version)}</bdi><span class="rail-update-label">${esc(label)}</span>`
    rail.title = `Vodka Rebirth v${version} · ${label}`
    rail.setAttribute('aria-label', rail.title)
  }
  const review = el<HTMLButtonElement>('menu-update')
  if (review) {
    review.hidden = !available
    review.disabled = updateBusy() || state.updateChecking
    if (available) review.innerHTML = icons.download + tx(canInstall ? 'Update v{0}' : 'View release v{0}', available.latestVersion)
  }
  const check = el<HTMLButtonElement>('menu-check')
  if (check) check.setAttribute('aria-disabled', String(state.updateChecking || state.updateInstalling))
  const versions = el<HTMLButtonElement>('menu-versions')
  if (versions) versions.disabled = updateBusy()
  const progress = el('update-progress')
  if (progress) {
    progress.hidden = !state.updateInstalling
    if (state.updateInstalling) drawInstallProgress(progress)
  }
  const banner = el('update-banner')
  if (!banner) return
  banner.hidden = !available || !state.ready || !!state.process?.active || state.updateInstalling ||
    available.latestVersion === state.dismissedVersion
  if (!available || banner.hidden) return
  const identity = `${available.tag}:${available.manifestSha256}:${canInstall}`
  if (banner.dataset.identity !== identity) {
    banner.dataset.identity = identity
    banner.dataset.version = available.latestVersion
    banner.innerHTML = `
      <div class="update-banner-head">
        ${icons.download}
        <div class="update-banner-copy">
          <strong>${tx('Vodka Rebirth {0} is available', available.latestVersion)}</strong>
          <small>${esc(releaseSummary(available))}</small>
        </div>
        <div class="update-banner-actions">
          <button type="button" class="btn sm ghost" data-action="dismiss-update">${tx('Later')}</button>
          <button type="button" class="btn sm primary" data-action="review-update">${tx(canInstall ? 'Update' : 'View release')}</button>
        </div>
      </div>`
  }
  banner.querySelector<HTMLButtonElement>('[data-action="review-update"]')!.disabled = updateBusy() || state.updateChecking
}

function drawInstallProgress(banner: HTMLElement): void {
  const p = state.updateProgress
  const msg = p?.message ? backendText(p.message) : t('Preparing update…')
  const hasTotal = p?.total != null && p.total > 0
  const pct = hasTotal ? Math.min(100, Math.round((p!.bytes / p!.total!) * 100)) : null
  const detail =
    p?.stage === 'downloading' && hasTotal
      ? `${t('{0} / {1}', formatBytes(p.bytes), formatBytes(p.total!))} (${pct}%)`
      : p?.stage === 'downloading' && p.bytes > 0
        ? formatBytes(p.bytes)
        : ''
  banner.innerHTML = `
    <div class="update-banner-head">
      <div class="update-banner-copy">
        <strong>${esc(msg)}</strong>
        ${detail ? `<small>${esc(detail)}</small>` : ''}
      </div>
    </div>
    <div class="update-banner-track${pct == null ? ' indeterminate' : ''}">
      <div class="update-banner-fill" style="width:${pct ?? 35}%"></div>
    </div>`
}

function showCheckResult(text: string, error = false, pending = false): void {
  const result = el('update-result')
  if (!result) return
  result.hidden = false
  result.classList.toggle('error', error)
  result.textContent = text
  if (!pending && !el('update-menu')?.matches(':popover-open')) setNotice(text, error)
}

async function checkForUpdates(manual: boolean): Promise<void> {
  if (!updateCheckConfigured()) {
    state.updateInfo = undefined
    if (manual) showCheckResult(t('Signed update checks are not configured in this build.'))
    return
  }
  if (state.updateChecking || state.updateInstalling || (!manual && (state.updateAutoChecked || state.updateInfo))) return
  if (!manual) state.updateAutoChecked = true
  state.updateChecking = true
  state.updateInfo = undefined
  if (manual) showCheckResult(t('Checking…'), false, true)
  drawUpdateUi()
  try {
    const info = await invoke<UpdateInfo>('check_update')
    if (!hasSignedUpdateMetadata(info) || info.currentVersion !== state.boot.appVersion) throw new Error(t('The signed update manifest could not be verified.'))
    state.updateInfo = info
    if (!state.dismissedVersion) {
      try { state.dismissedVersion = localStorage.getItem(laterKey) ?? '' } catch { /* session only */ }
    }
    if (manual) showCheckResult(info.updateAvailable
      ? t('Vodka Rebirth {0} is available', info.latestVersion)
      : t("You're up to date"))
  } catch (error) {
    // A failed check cannot keep a prior candidate looking currently verified.
    state.updateInfo = undefined
    if (manual) showCheckResult(backendText(String(error)), true)
  } finally {
    state.updateChecking = false
    drawUpdateUi()
  }
}

function guardRepeat(event: KeyboardEvent): void {
  if (event.repeat && (event.key === 'Enter' || event.key === ' ')) event.preventDefault()
}

function showUpdate(): void {
  if (!updateCheckConfigured()) return
  const info = state.updateInfo
  if (!hasSignedUpdateMetadata(info) || info.currentVersion !== state.boot.appVersion || !info.updateAvailable || state.updateChecking || updateBusy() || document.querySelector('dialog.version-picker')) return
  const canInstall = updateInstallationReady()
  const identity = { tag: info.tag, manifestSha256: info.manifestSha256 }
  const dialog = document.createElement('dialog')
  dialog.className = 'version-picker'
  dialog.setAttribute('aria-labelledby', 'version-title')
  const size = info.assetSize ? ` · ${formatBytes(info.assetSize)}` : ''
  dialog.innerHTML = `
    <h2 id="version-title">${tx('Vodka Rebirth {0} is available', info.latestVersion)}${esc(size)}</h2>
    <p>${tx('Installed v{0}', info.currentVersion)}</p>
    <p>${tx('The release manifest and expected package identity were authenticated with the trusted signing key. GitHub release notes are not signed.')}</p>
    <div class="release-notes" tabindex="0" dir="auto">${esc(info.notes.trim() || info.releaseName)}</div>
    <p>${tx(canInstall ? 'Your settings, saves and shader cache are kept.' : 'Update installation is not available in this build.')}</p>
    <div class="version-actions">
      <button class="btn" type="button" autofocus>${tx(canInstall ? 'Cancel' : 'Close')}</button>
      ${canInstall ? `<button class="btn primary" type="button">${tx('Update & Restart')}</button>` :
        `<button class="btn" type="button" data-action="open-link" data-link="releases">${tx('Open releases')}</button>`}
    </div>`
  const [cancel, next] = dialog.querySelectorAll('button')
  dialog.onkeydown = guardRepeat
  dialog.onclose = () => dialog.remove()
  cancel.onclick = () => dialog.close()
  if (canInstall) next.onclick = event => {
    if (!dialog.open || event.detail > 1) return
    dialog.close()
    void installUpdate(info, identity)
  }
  document.querySelector('#app')!.append(dialog)
  dialog.showModal()
}

// Lock the editable regions, keeping the progress banner and window buttons
// available. A picker opened before the lock may return even after a failed
// update. Its result belongs to the previous revision and must be discarded.
function setUpdateEditingLocked(locked: boolean): void {
  state.updateInstalling = locked
  if (locked) {
    state.updateRevision++
    state.cacheEdit = undefined
    const cache = el<HTMLInputElement>('path-cacheDir')
    if (cache) cache.value = cache.title = state.config.paths.cacheDir
    state.capturingBind = null
  }
  for (const region of document.querySelectorAll<HTMLElement>('.rail, .page-head, #pane, .actionbar, #palette-drawer')) {
    region.inert = locked
  }
}

function updateLocksClose(): boolean {
  return state.updateInstalling && (state.updateProgress?.stage === 'installing' || state.updateProgress?.stage === 'restarting')
}

// Fetch only on request. Keep the selected tag local to this dialog, separate
// from the latest-version banner and any in-flight startup update check.
async function showPreviousVersions(): Promise<void> {
  if (!updateCheckConfigured()) return
  if (updateBusy() || document.querySelector('dialog.version-picker')) return
  const dialog = document.createElement('dialog')
  dialog.className = 'version-picker'
  dialog.setAttribute('aria-labelledby', 'version-title')
  dialog.innerHTML = `
    <h2 id="version-title">${tx('Previous versions')}</h2>
    <p role="status">${tx('Loading versions…')}</p>
    <div class="select-wrap" hidden>
      <select class="select-native" aria-label="${tx('Choose a version')}"></select>
      <span class="select-chevron">${icons.chevron}</span>
    </div>
    <div id="history-notes" class="release-notes" tabindex="0" dir="auto" hidden></div>
    <p id="history-verification" hidden>${tx('The release manifest and expected package identity were authenticated with the trusted signing key. GitHub release notes are not signed.')}</p>
    <p>${tx('Previous releases are for reference only. Installation from history is not available.')}</p>
    <div class="version-actions">
      <button class="btn" type="button" autofocus>${tx('Close')}</button>
      <button class="btn" type="button" data-action="open-link" data-link="releases">${tx('Open releases')}</button>
    </div>`
  const status = dialog.querySelector('p')!
  const picker = dialog.querySelector('select')!
  const notes = dialog.querySelector<HTMLElement>('#history-notes')!
  const [cancel] = dialog.querySelectorAll('button')
  dialog.onkeydown = guardRepeat
  cancel.onclick = () => dialog.close()
  dialog.onclose = () => {
    closeDropdown(dialog)
    dialog.remove()
  }
  document.querySelector('#app')!.append(dialog)
  dialog.showModal()
  try {
    const versions = await invoke<UpdateInfo[]>('previous_releases')
    if (!dialog.open) return
    if (!Array.isArray(versions) || !versions.every(hasSignedUpdateMetadata)) {
      status.textContent = t('The signed update manifest could not be verified.')
      return
    }
    if (!versions.length) {
      status.textContent = t('No older versions available.')
      return
    }
    status.textContent = t('Choose a version')
    picker.add(new Option(t('Choose a version'), '', true, true))
    for (const { latestVersion, assetSize } of versions) {
      const size = assetSize ? ' · ' + formatBytes(assetSize) : ''
      const option = new Option('v' + latestVersion + size, latestVersion)
      option.dir = 'ltr'
      picker.add(option)
    }
    picker.parentElement!.hidden = false
    const verification = dialog.querySelector<HTMLElement>('#history-verification')
    if (verification) verification.hidden = false
    picker.onchange = () => {
      const release = versions.find(v => v.latestVersion === picker.value)
      notes.hidden = !release
      notes.textContent = release ? release.notes.trim() || release.releaseName : ''
    }
    syncDropdowns(picker)
    dropdownTarget(picker)?.focus()
  } catch {
    status.textContent = t('Could not load previous versions. Check your connection and try again.')
  }
}

async function installUpdate(reviewed?: UpdateInfo, identity?: UpdateIdentity): Promise<void> {
  // The dialog is the only caller. The native worker authenticates the same
  // reviewed identity again; a tag alone is never an installation request.
  if (!updateInstallationReady() || state.updateInstalling) return
  if (!identity || !currentUpdateCandidate(reviewed, identity)) {
    setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
    return
  }
  if (state.editingProfile || state.modsBusy || state.setupBusy || state.experimentalImportPending || state.experimentalActivationPending || state.runtimeAuto?.active) {
    setNotice(t('Wait for the current task to finish before updating.'), true)
    return
  }
  if (isBusyProcess()) {
    setNotice(t('Stop VODKA before installing an update.'), true)
    return
  }
  if (state.runtimeBusy) {
    setNotice(t('Wait for runtime installation to finish before updating.'), true)
    return
  }
  setUpdateEditingLocked(true)
  state.updateProgress = { stage: 'checking', message: 'Preparing update…', bytes: 0, total: null }
  views.updateChrome()
  try {
    await flushPendingWrites()
    if (!currentUpdateCandidate(reviewed, identity)) {
      throw new Error(t('Something changed since the preview, so nothing was changed. Review it again.'))
    }
    if (isBusyProcess() || state.editingProfile || state.modsBusy || state.setupBusy || state.runtimeBusy ||
        state.experimentalImportPending || state.experimentalActivationPending || state.runtimeAuto?.active) {
      throw new Error(t('Wait for the current task to finish before updating.'))
    }
    await invoke<void>('install_update', { tag: identity.tag, manifestSha256: identity.manifestSha256 })
    // Acceptance only starts the native helper handoff. Keep the UI locked
    // until the old process exits; never claim the replacement already happened.
    state.updateProgress = { stage: 'restarting', message: 'Restarting to complete update…', bytes: 0, total: null }
    views.updateChrome()
  } catch (error) {
    state.updateInfo = undefined
    setUpdateEditingLocked(false)
    state.updateProgress = undefined
    setNotice(error, true)
    views.updateChrome()
    state.runtimeAuto?.settled()
  }
}

export { checkForUpdates, dismissUpdate, drawUpdateUi, guardRepeat, showPreviousVersions, showUpdate, updateLocksClose, updateMenu }
