import { invoke } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import { confirmAction } from './confirm'
import { icons } from './controls'
import { setNotice } from './feedback'
import { t } from './i18n'
import { formatBytes, isBusyProcess, settingValue, tx } from './render'
import { saveTitleSetting } from './persistence'
import { flushPendingWrites } from './flush'
import { state } from './state'
import type { ExperimentalActivationStatus, ExperimentalActivationPreview, ExperimentalRuntimeStatus, Values, Package, RuntimeStatus } from './types'
import { esc } from './ui'
import { views } from './views'

type ExperimentalOffer = {
  id: string; title: string; detail: string; publisher: string; asset: string; bytes: number; links: [string, string][]
}

// These are inert, explicit downloads/imports, never an install or execution allowlist.
function experimentalRuntimeOffers(): ExperimentalOffer[] {
  return [
    { id: 'dlss-latewarp', title: 'NVIDIA Reflex 2 Frame Warp 310.7',
      publisher: 'GitHub · skuza-oss/vodka-runtimes · latewarp-310.7', asset: 'nvngx_latewarp.dll', bytes: 931952,
      detail: t('NVIDIA-signed file expected; all RTX cards, but official Frame Warp does not support DLSS Frame Generation.'),
      links: [['frame-warp-info', 'NVIDIA Reflex 2'], ['dlss-license', 'NVIDIA RTX SDKs']] },
    { id: 'dlss-nr', title: 'DLSS 5 Neural Rendering 310.9.16 (RTX 50, NVIDIA-signed)',
      publisher: 'GitHub · NVIDIAGameWorks/rtx-remix · remix-1.6.1', asset: 'rtx-remix-for-x64-games-release-remix-1.6.1.zip', bytes: 557087446,
      detail: t('NVIDIA-signed file expected; official Neural Rendering is for RTX 50 Series.'),
      links: [['nr-release', 'NVIDIA RTX Remix 1.6.1'], ['nr-license', 'NVIDIA RTX Remix']] },
    { id: 'dlss-nr-compat', title: 'DLSS 5 Neural Rendering 310.9.16 (RTX 20/30/40, unsigned openNR)',
      publisher: 'GitHub · ShyVortex/dlss-unlocked · NR-v0.10.11', asset: 'dlss-unlocked-standalone-NR-v0.10.11.zip', bytes: 745405590,
      detail: t('Unsigned community model for RTX 20/30/40, not supported by NVIDIA.'),
      links: [['open-nr-license', 'openNR / DLSS Unlocked'], ['dlss-license', 'NVIDIA RTX SDKs']] },
    { id: 'dlss-int8', title: 'DLSS INT8 Accelerator 0.4.3-bugfix2',
      publisher: 'GitHub · sdli1995/dlssg_for_sm86 · 0.4.3-bugfix2', asset: 'dlssg-release-0.4.3-bugfix2-x64.zip', bytes: 145644848,
      detail: t('Community INT8 proxy for RTX 20/30, not RTX 40.'),
      links: [['int8-notices', 'DLSSG for SM86'], ['dlss-license', 'NVIDIA RTX SDKs'], ['xess-license', 'Intel XeSS SDK']] },
    { id: 'mfg', title: 'Universal MFG-Unlocker 1.7.3',
      publisher: 'GitHub · dashdogy/MFG-Unlocker · v1.7.3', asset: 'MFGUnlocker-v1.7.3.zip', bytes: 5365303,
      detail: t('Unsigned community unlocker; native DLSS Frame Generation 2x on RTX 40 does not need it.'),
      links: [['mfg-notice', 'MFG-Unlocker'], ['xess-license', 'Intel XeSS SDK']] },
  ]
}

function experimentalRuntimeOffer(id: string): ExperimentalOffer | undefined {
  return experimentalRuntimeOffers().find(offer => offer.id === id)
}

function experimentalRuntimeBlocked(): boolean {
  return state.boot?.platform?.experimentalRuntimeImport !== true || state.runtimeBusy ||
    !!state.runtimeAuto?.active || !!state.setupBusy || state.updateInstalling ||
    state.editingProfile || isBusyProcess()
}

function validExperimentalStatuses(statuses: ExperimentalRuntimeStatus[]): boolean {
  const offers = experimentalRuntimeOffers()
  return Array.isArray(statuses) && statuses.length === offers.length && offers.every(offer => {
    const rows = statuses.filter(row => row.id === offer.id)
    const row = rows[0]
    return rows.length === 1 && ['notImported', 'matched', 'incomplete'].includes(row.state) &&
      Array.isArray(row.files) && row.files.every(file => typeof file === 'string')
  })
}

export function renderExperimentalRuntimes(): string {
  if (state.boot?.platform?.experimentalRuntimeImport !== true) return ''
  const blocked = activationBlocked() || state.experimentalActivationPending || state.runtimeLoading || !state.config.paths.larpExe
  return `<section aria-labelledby="experimental-runtime-heading">
    <div class="card-head">
      <h2 class="card-title" id="experimental-runtime-heading">${tx('Experimental runtimes')}</h2>
      <button type="button" class="btn sm" id="recheck-experimental-runtimes" data-action="refresh-experimental-runtimes"${blocked ? ' disabled' : ''}>${icons.shieldCheck}${tx('Recheck experimental imports')}</button>
    </div>
    <p class="runtime-detail">${tx('Install audited components individually. Automatic downloads are not available.')}</p>
    <p class="runtime-detail">${tx('Verified confirms the installed files, not whether the graphics feature is enabled.')}</p>
    ${state.experimentalActivation?.reviewRequired && !state.experimentalActivation.selected ? `<p class="runtime-detail">${tx('Experimental activation review required.')}</p>` : ''}
    ${experimentalRuntimeOffers().map(offer => {
      const row = state.experimentalImports?.find(status => status.id === offer.id)
      const actual = state.runtimesChecked ? state.packages.find(pkg => pkg.id === offer.id) : undefined
      const transferError = state.experimentalTransferErrors[offer.id]
      const activationError = state.experimentalActivationErrors[offer.id]
      const id = 'experimental-' + esc(offer.id)
      const runtimeId = esc(offer.id)
      const working = state.runtimeBusy && state.runtimeProgress?.id === offer.id
      const status = working ? 'Downloading' : state.runtimeLoading ? 'Checking' : actual?.status ?? 'Unavailable'
      const label = status === 'Downloading' ? 'Downloading' : status === 'Checking' ? 'Checking.' :
        status === 'Verified' ? 'Verified' : status === 'Installed' ? 'Needs repair' :
        status === 'Missing' ? 'Not installed' : 'Status unavailable'
      const dot = status === 'Verified' ? 'ok' : status === 'Downloading' ? 'live' : status === 'Installed' ? 'warn' : 'hollow'
      return `<article class="runtime-row">
        <div class="runtime-info">
          <div class="runtime-title-line">
            <span class="dot ${dot}" id="rt-dot-${id}"></span>
            <h3 class="runtime-title" id="package-${id}">${tx(offer.title)}</h3>
          </div>
          <p class="runtime-detail">${esc(offer.detail)}</p>
          <p class="runtime-files-note" id="experimental-activation-label-${runtimeId}">${esc(activationStatusLabel(offer.id))}</p>
          ${actual?.missing.length ? `<p class="runtime-files-note">${tx('Missing: {0}', actual.missing.join(', '))}</p>` : ''}
          ${actual?.mismatched.length ? `<p class="runtime-files-note">${tx('SHA-256 differs: {0}', actual.mismatched.join(', '))}</p>` : ''}
          ${transferError ? `<p class="runtime-files-note experimental-transfer-error" role="alert">${esc(transferError)}</p>` : ''}
          ${activationError ? `<p class="runtime-files-note experimental-transfer-error" role="alert">${tx('Activation failed: {0}', activationError)}</p>` : ''}
        </div>
        <div class="runtime-actions" role="group" aria-labelledby="package-${id}">
          <span class="component-status" id="badge-${id}" data-status="${status}">${status === 'Checking' ? esc(t(label).replace(/[.。…]+$/u, '') + '...') : tx(label)}</span>
          ${actual?.status !== 'Verified' && !working ? `<button type="button" class="btn sm ${actual?.status === 'Installed' ? 'primary' : ''}" data-action="download-experimental-runtime" data-experimental-runtime="${runtimeId}" data-unavailable="${!actual || !row}"${blocked || !actual || !row ? ' disabled' : ''}>
            ${actual?.status === 'Installed' ? tx('Repair') : icons.download + tx('Install')}
          </button>` : ''}
          <button type="button" class="btn sm ghost icon-only component-more" id="more-${id}" popovertarget="actions-${id}" aria-label="${tx('More actions for {0}', t(offer.title))}">?</button>
          <div popover="auto" id="actions-${id}" class="component-menu" role="group" aria-labelledby="package-${id}">
            <button type="button" class="btn sm ghost" data-action="import-experimental-runtime" data-experimental-runtime="${runtimeId}" data-unavailable="${!row || !actual}"${blocked || !row || !actual ? ' disabled' : ''}>${icons.upload}${tx('Import file.')}</button>
            <button type="button" class="btn sm ghost" data-open-runtime-folder="${runtimeId}"${!state.config.paths.larpExe ? ' disabled' : ''}>${icons.folder}${tx('Open folder')}</button>
            ${renderExperimentalActivation(offer.id, blocked, actual?.status === 'Verified')}
            ${offer.links.map(([alias, name]) => `<button type="button" class="btn sm ghost" data-action="open-link" data-link="${esc(alias)}">${alias === 'nr-release' || alias === 'frame-warp-info' ? tx('Read the official release and SDK notices') : tx('Read license: {0}', name)}</button>`).join('')}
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
    }).join('')}
  </section>`
}

export async function refreshExperimentalRuntimes(reportError = true): Promise<void> {
  if (experimentalRuntimeBlocked() || state.experimentalImportPending || state.experimentalRuntimeLoading || state.experimentalActivationPending) return
  const request = ++state.experimentalRuntimeRequest
  state.experimentalRuntimeLoading = true
  if (state.tab === 'System') views.renderPane()
  try {
    const next = await invoke<ExperimentalRuntimeStatus[]>('experimental_runtime_status', {})
    if (request !== state.experimentalRuntimeRequest) return
    if (!validExperimentalStatuses(next)) throw new Error(t('Status unavailable'))
    state.experimentalImports = next
  } catch (error) {
    if (request === state.experimentalRuntimeRequest) {
      state.experimentalImports = undefined
      if (reportError) setNotice(error, true)
    }
  } finally {
    if (request === state.experimentalRuntimeRequest) {
      state.experimentalRuntimeLoading = false
      if (state.tab === 'System') views.renderPane()
      else views.updateChrome()
    }
  }
}

export async function importExperimentalRuntime(id: string): Promise<void> {
  await transferExperimentalRuntime(id, false)
}

export async function downloadExperimentalRuntime(id: string): Promise<void> {
  await transferExperimentalRuntime(id, true)
}


type ExperimentalGraphicsReview = {
  key: 'frame_warp' | 'neural_rendering'
  dataDir: string; profile: string; revision: number; values: Values
}

function experimentalSettingKey(id: string): 'frame_warp' | 'neural_rendering' | undefined {
  return id === 'dlss-latewarp' ? 'frame_warp' : (id === 'dlss-nr' || id === 'dlss-nr-compat') ? 'neural_rendering' : undefined
}

function experimentalSettingLabel(id: string): string {
  return id === 'dlss-latewarp' ? 'Reflex Frame Warp' : 'Neural Rendering'
}

function experimentalGraphicsConflict(values: Values): string | undefined {
  if (!['default', 'off'].includes(values.frame_generation ?? 'default'))
    return t('Frame Generation must be Off for this experimental component.')
  if (!['default', 'dlss', 'fsr', 'xess'].includes(values.upscaler ?? 'default'))
    return t('Choose DLSS, FSR or XeSS to adjust this.')
  return undefined
}

async function readExperimentalGraphics(id: string): Promise<ExperimentalGraphicsReview> {
  const key = experimentalSettingKey(id)
  if (!key) throw new Error(t('Activation status unavailable'))
  await flushPendingWrites()
  const dataDir = state.config.paths.dataDir
  const profile = state.config.activeProfile
  const revision = state.updateRevision
  const request = state.settingsRequest
  if (!dataDir) throw new Error(t('Activation status unavailable'))
  const values = await invoke<Values>('load_settings', { dataDir })
  if (dataDir !== state.config.paths.dataDir || profile !== state.config.activeProfile ||
      revision !== state.updateRevision || request !== state.settingsRequest ||
      state.savingCount || Object.keys(state.pendingSettingWrites).length)
    throw new Error(t('Something changed since the preview, so nothing was changed. Review it again.'))
  const conflict = experimentalGraphicsConflict(values)
  if (conflict) throw new Error(conflict)
  return { key, dataDir, profile, revision, values }
}

async function recheckExperimentalGraphics(id: string, reviewed: ExperimentalGraphicsReview): Promise<ExperimentalGraphicsReview> {
  const fresh = await readExperimentalGraphics(id)
  if (fresh.dataDir !== reviewed.dataDir || fresh.profile !== reviewed.profile || fresh.revision !== reviewed.revision ||
      [reviewed.key, 'frame_generation', 'upscaler'].some(key => (fresh.values[key] ?? 'default') !== (reviewed.values[key] ?? 'default')))
    throw new Error(t('Something changed since the preview, so nothing was changed. Review it again.'))
  return fresh
}

function experimentalGraphicsConsent(id: string, review: ExperimentalGraphicsReview): string {
  return `<p>${tx('Install turns on {0} in the current graphics profile. Frame Generation and the upscaler are unchanged.', t(experimentalSettingLabel(id)))}</p>
    ${review.profile === 'Default' && review.values[review.key] !== 'on' ? `<p>${tx('Saving this setting creates a custom profile from Default.')}</p>` : ''}
    <p>${tx('This applies only on the next Play with a verified signed release and compatible settings.')}</p>`
}

async function enableExperimentalGraphics(id: string, review: ExperimentalGraphicsReview, stillCurrent: () => boolean): Promise<void> {
  const fresh = await recheckExperimentalGraphics(id, review)
  if (!stillCurrent()) throw new Error(t('Something changed since the preview, so nothing was changed. Review it again.'))
  // Synchronize the freshly read settings before using the normal profile-aware
  // save path. There is no pending settings write at this point.
  state.values = fresh.values
  state.settingsLoaded = true
  if (fresh.values[fresh.key] === 'on') return
  saveTitleSetting(fresh.key, 'on')
  await flushPendingWrites()
  const saved = await readExperimentalGraphics(id)
  if (!stillCurrent() || saved.dataDir !== fresh.dataDir || saved.revision !== fresh.revision ||
      (fresh.profile !== 'Default' && saved.profile !== fresh.profile))
    throw new Error(t('Graphics setting could not be verified after saving.'))
  state.values = saved.values
  if (saved.values[saved.key] !== 'on') throw new Error(t('Graphics setting could not be verified after saving.'))
}

// This is the native-installed inventory, distinct from the private staged
// inventory. All five catalog IDs must be present and Verified is exact-byte
// integrity only. Never assign a badge on the evidence of a transfer alone.
function validActualRuntimeStatuses(packages: Package[]): boolean {
  return Array.isArray(packages) && new Set(packages.map(pkg => pkg.id)).size === packages.length &&
    packages.every(pkg => typeof pkg.id === 'string' && typeof pkg.title === 'string' &&
      typeof pkg.detail === 'string' && typeof pkg.folder === 'string' &&
      ['Verified', 'Installed', 'Missing'].includes(pkg.status) &&
      Array.isArray(pkg.missing) && pkg.missing.every(file => typeof file === 'string') &&
      Array.isArray(pkg.mismatched) && pkg.mismatched.every(file => typeof file === 'string') &&
      (pkg.status !== 'Verified' || !pkg.missing.length && !pkg.mismatched.length)) &&
    experimentalRuntimeOffers().every(offer => packages.some(pkg => pkg.id === offer.id))
}

async function transferExperimentalRuntime(id: string, download: boolean): Promise<void> {
  const offer = experimentalRuntimeOffer(id)
  const row = state.experimentalImports?.find(row => row.id === id)
  const actual = state.runtimesChecked ? state.packages.find(pkg => pkg.id === id) : undefined
  if (!offer || !row || !actual || !state.config.paths.larpExe || activationBlocked() || state.runtimeLoading || state.experimentalActivationPending ||
      (download && actual.status === 'Verified')) return
  const revision = state.updateRevision
  const core = state.config.paths.larpExe
  const reviewedRequest = state.experimentalRuntimeRequest
  const reviewedActual = state.runtimeRequest
  const needsDownload = download && row.state !== 'matched'
  const current = () => !experimentalRuntimeBlocked() && revision === state.updateRevision &&
    core === state.config.paths.larpExe && reviewedRequest === state.experimentalRuntimeRequest &&
    reviewedActual === state.runtimeRequest
  state.experimentalImportPending = true
  views.updateChrome()
  let ownsBusy = false
  let transferRequest: number | undefined
  let actualRequest: number | undefined
  let transferFailed = false
  let installFailed = false
  try {
    const sourceDir = download ? undefined : await open({ directory: true, multiple: false, title: t('Choose folder') })
    if (!download && (typeof sourceDir !== 'string' || !sourceDir.trim())) return
    if (!current()) {
      setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
      return
    }
    const body = `<p>${esc(offer.detail)}</p>
      ${needsDownload ? `<p>${tx('Download source: {0}', offer.publisher) + ' (' + tx(id === 'dlss-nr' ? 'Official vendor source' : 'Third-party source') + ')'}</p>
        <p><bdi dir="ltr">${esc(offer.asset)}</bdi> · ${tx('Download size: {0}', formatBytes(offer.bytes))}</p>`
        : download ? `<p>${tx('Runtime files')}: <bdi dir="ltr">${esc(row.files.join(', '))}</bdi></p>`
        : `<p><bdi dir="ltr">${esc(sourceDir as string)}</bdi></p>`}
      ${!download && id === 'dlss-nr' ? `<p>${tx('Select the extracted official RTX Remix folder containing nvngx_dlssnr.dll.')}</p>` : ''}
      ${offer.links.map(([alias, name]) => `<p><button type="button" class="link-btn" data-link="${esc(alias)}">${alias === 'nr-release' || alias === 'frame-warp-info' ? tx('Read the official release and SDK notices') : tx('Read license: {0}', name)}</button></p>`).join('')}
      <p role="alert"></p>
      <p>${needsDownload
        ? tx('I confirm that I am authorized to download, use and copy these files and accept the applicable license terms. Community or unsigned components may contain untrusted code. An exact hash match does not establish safety.')
        : tx('I confirm that I am authorized to use and copy these files and accept the applicable license terms. An exact hash match does not establish safety.')}</p>
      <p>${tx('Install the verified files into the local Rebirth runtime folder without changing graphics settings.')}</p>`
    if (!await confirmAction(t(offer.title), body, t('Accept license and install'))) return
    if (!current()) {
      setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
      return
    }
    state.runtimeBusy = ownsBusy = true
    delete state.experimentalTransferErrors[id]
    const request = ++state.experimentalRuntimeRequest
    transferRequest = request
    const consent = { runtimeId: id, licenseAccepted: true, riskAccepted: true }
    const stillCurrent = () => request === state.experimentalRuntimeRequest && revision === state.updateRevision &&
      core === state.config.paths.larpExe && reviewedActual === state.runtimeRequest && !isBusyProcess() &&
      !state.updateInstalling && !state.editingProfile && !state.setupBusy
    const redraw = () => { if (state.tab === 'System') views.renderPane(); else views.updateChrome() }
    setNotice()
    if (needsDownload || !download) {
      if (needsDownload) state.experimentalDownloadId = id
      state.runtimeProgress = { id, message: needsDownload ? t('Downloading') : t('Preparing.'), bytes: 0, total: null }
      redraw()
      const next = needsDownload
        ? await invoke<ExperimentalRuntimeStatus[]>('download_experimental_runtime', consent)
        : await invoke<ExperimentalRuntimeStatus[]>('import_experimental_runtime', { ...consent, sourceDir })
      if (request !== state.experimentalRuntimeRequest) return
      if (!validExperimentalStatuses(next) || !next.some(row => row.id === id && row.state === 'matched'))
        throw new Error(t('Status unavailable'))
      state.experimentalImports = next
    }
    // A verified stage is reusable but is not yet the actual installation.
    if (!stillCurrent()) throw new Error(t('Something changed since the preview, so nothing was changed. Review it again.'))
    state.experimentalDownloadId = undefined
    state.runtimeProgress = { id, message: t('Installing {0}.', t(offer.title)), bytes: 0, total: null }
    actualRequest = ++state.runtimeRequest
    redraw()
    const installed = await invoke<Package[]>('install_experimental_runtime', consent)
    if (actualRequest !== state.runtimeRequest || core !== state.config.paths.larpExe || revision !== state.updateRevision) return
    if (!validActualRuntimeStatuses(installed)) throw new Error(t('Status unavailable'))
    state.packages = installed
    state.runtimesChecked = true
    if (!installed.some(pkg => pkg.id === id && pkg.status === 'Verified')) throw new Error(t('Status unavailable'))
    setNotice(t('Verified') + ': ' + t(offer.title))
  } catch (error) {
    if (ownsBusy && transferRequest !== state.experimentalRuntimeRequest) return
    if (ownsBusy) {
      state.experimentalTransferErrors[id] = String(error)
      if (actualRequest === undefined) {
        state.experimentalImports = undefined
        transferFailed = true
      } else if (actualRequest === state.runtimeRequest) installFailed = true
    }
    setNotice(error, true)
  } finally {
    if (ownsBusy) {
      state.runtimeBusy = false
      state.experimentalDownloadId = undefined
      if (state.runtimeProgress?.id === id) state.runtimeProgress = undefined
    }
    state.experimentalImportPending = false
    if (state.tab === 'System') views.renderPane()
    else views.updateChrome()
    if (transferFailed) await refreshExperimentalRuntimes(false)
    if (installFailed && actualRequest === state.runtimeRequest && core === state.config.paths.larpExe) {
      // Read the actual local inventory again after a failed install; the exact
      // staged data remains available for retry and the meaningful error stays.
      const check = ++state.runtimeRequest
      state.runtimeLoading = true
      try {
        const result = await invoke<RuntimeStatus>('runtime_status', { larpExe: core })
        if (check === state.runtimeRequest && core === state.config.paths.larpExe && validActualRuntimeStatuses(result.packages)) {
          state.packages = result.packages
          state.runtimesChecked = true
        }
      } catch { /* Preserve the original install error. */ }
      finally {
        if (check === state.runtimeRequest) {
          state.runtimeLoading = false
          if (state.tab === 'System') views.renderPane()
          else views.updateChrome()
        }
      }
    }
    if (ownsBusy && isActivationExperimental(id) && transferRequest === state.experimentalRuntimeRequest)
      await refreshExperimentalActivation(false)
  }
}

function isActivationExperimental(id: string): boolean {
  return id === 'dlss-latewarp' || id === 'dlss-nr' || id === 'dlss-nr-compat'
}

function validActivationStatus(status: ExperimentalActivationStatus): boolean {
  return !!status && typeof status.available === 'boolean' && typeof status.reviewRequired === 'boolean' &&
    (status.selected === null || isActivationExperimental(status.selected)) &&
    Array.isArray(status.lanes) && status.lanes.length === 3 &&
    ['dlss-latewarp', 'dlss-nr', 'dlss-nr-compat'].every(id => {
      const rows = status.lanes.filter(lane => lane.id === id)
      const lane = rows[0]
      return rows.length === 1 && typeof lane.eligible === 'boolean' &&
        ['ready', 'unsupportedHardware', 'driverRequired', 'notDownloaded', 'releaseRequired'].includes(lane.reason) &&
        (lane.eligible === (status.available && lane.reason === 'ready'))
    }) && (status.selected === null || !status.reviewRequired && status.available &&
      status.lanes.some(lane => lane.id === status.selected && lane.eligible && lane.reason === 'ready'))
}

function activationBlocked(): boolean {
  return experimentalRuntimeBlocked() || state.experimentalImportPending ||
    state.experimentalRuntimeLoading || state.experimentalActivationLoading
}

function canEnableExperimental(id: string): boolean {
  const status = state.experimentalActivation
  return isActivationExperimental(id) && status?.available === true &&
    status.lanes.some(lane => lane.id === id && lane.eligible && lane.reason === 'ready')
}

function activationStatusLabel(id: string): string {
  // INT8 and MFG use the original explicit launch options, not the selected neural/Frame Warp lane.
  if (id === 'dlss-int8' || id === 'mfg') {
    if (state.hardwarePending || state.runtimeLoading) return t('Checking…')
    const arch = state.hardware?.arch ?? ''
    const older = ['ampere', 'rtx30', 'turing', 'rtx20'].includes(arch)
    const ada = ['ada', 'rtx40'].includes(arch)
    if (!older && !(id === 'mfg' && ada)) return t('Not supported on this GPU.')
    if (!state.runtimesChecked) return t('Status unavailable')
    if (state.packages.find(pkg => pkg.id === id)?.status !== 'Verified') return t('Download or import the exact component first.')
    const launch = state.config.launch
    if (id === 'dlss-int8') return launch.dlssInt8 && launch.dlssInt8 !== 'off'
      ? t('Selected for next Play') : t('Turn on {0} first.', t('DLSS INT8 acceleration'))
    if (launch.mfgUnlocker) return t('Use the installed MFG-Unlocker in System → Runtimes. Clear any custom DLL override.')
    if (!launch.useMfgUnlocker) return t('Turn on {0} first.', t('Unlock frame generation'))
    const fg = settingValue('frame_generation')
    const gen = settingValue('frame_generator')
    const int8 = launch.dlssInt8 && launch.dlssInt8 !== 'off'
    return ['default', 'dlss'].includes(gen) && (older && !int8 && ['2x', '3x', '4x'].includes(fg) || ada && ['3x', '4x'].includes(fg))
      ? t('Selected for next Play') : t('Only used with DLSS Frame Generation.')
  }
  if (!isActivationExperimental(id)) return t('Activation status unavailable')
  if (state.experimentalActivationLoading) return t('Checking…')
  const status = state.experimentalActivation
  if (!status) return t('Activation status unavailable')
  const lane = status.lanes.find(row => row.id === id)
  if (!lane) return t('Activation status unavailable')
  if (status.selected === id && status.reviewRequired) return t('Experimental activation review required.')
  if (status.selected === id && status.available && lane.eligible) {
    const key = experimentalSettingKey(id)
    const conflict = experimentalGraphicsConflict({ frame_generation: settingValue('frame_generation'), upscaler: settingValue('upscaler') })
    if (conflict) return conflict
    if (state.experimentalActivationErrors[id]) return t('Experimental activation review required.')
    if (key && settingValue(key) !== 'on') return t('Turn on {0} first.', t(experimentalSettingLabel(id)))
    return t('Selected for next Play')
  }
  switch (lane.reason) {
    case 'ready': return t('Eligible for activation')
    case 'unsupportedHardware': return t('Not supported on this GPU.')
    case 'driverRequired': return t('A compatible NVIDIA driver is required.')
    case 'notDownloaded': return t('Download or import the exact component first.')
    case 'releaseRequired': return t('A verified signed release is required to activate this component.')
  }
}

function renderExperimentalActivation(id: string, blocked: boolean, installed: boolean): string {
  const status = state.experimentalActivation
  const key = experimentalSettingKey(id)
  const selected = status?.selected === id
  const enable = installed && canEnableExperimental(id) &&
    (!selected || !!key && settingValue(key) !== 'on' || !!state.experimentalActivationErrors[id])
  return `${enable ? `<button type="button" class="btn sm ghost" data-action="review-experimental-activation"
      data-experimental-activation="${esc(id)}"${blocked ? ' disabled' : ''}>${tx('Enable')}</button>` : ''}
    ${selected ? `<button type="button" class="btn sm ghost" data-action="revoke-experimental-activation"
      data-experimental-activation="${esc(id)}"${blocked ? ' disabled' : ''}>${tx('Disable')}</button>` : ''}
    ${id === 'dlss-latewarp' && status?.reviewRequired && !status.selected ? `<button type="button" class="btn sm ghost"
      data-action="revoke-experimental-activation" data-experimental-activation="stale"${blocked ? ' disabled' : ''}>${tx('Disable experimental consent')}</button>` : ''}`
}
export async function refreshExperimentalActivation(reportError = true): Promise<void> {
  if (experimentalRuntimeBlocked() || state.experimentalImportPending || state.experimentalActivationPending ||
      state.experimentalActivationLoading) return
  const request = ++state.experimentalActivationRequest
  state.experimentalActivationLoading = true
  if (state.tab === 'System') views.renderPane()
  else views.refreshSettingsViewPreservingFocus()
  try {
    const next = await invoke<ExperimentalActivationStatus>('experimental_activation_status', {})
    if (request !== state.experimentalActivationRequest) return
    if (!validActivationStatus(next)) throw new Error(t('Activation status unavailable'))
    state.experimentalActivation = next
  } catch (error) {
    if (request === state.experimentalActivationRequest) {
      state.experimentalActivation = undefined
      if (reportError) setNotice(error, true)
    }
  } finally {
    if (request === state.experimentalActivationRequest) {
      state.experimentalActivationLoading = false
      if (state.tab === 'System') views.renderPane()
      else {
        views.refreshSettingsViewPreservingFocus()
        views.updateChrome()
      }
    }
  }
}

function experimentalActivationPin(id: string): Omit<ExperimentalActivationPreview, 'buildId'> | undefined {
  if (id === 'dlss-latewarp') return { id, member: 'nvngx_latewarp.dll', size: 931952,
    sha256: '4cd075c1602458f731480db39c8c84965fb15c36e77c5ecc3304a6c199a893d2' }
  if (id === 'dlss-nr-compat') return { id, member: 'nvngx_dlssnr.dll', size: 276162560,
    sha256: 'cdfa6c1ec784867182164c7836f324f087b5c9f374d0c9fe46f54999feabf3ed' }
  if (id === 'dlss-nr') return { id, member: 'nvngx_dlssnr.dll', size: 266424944,
    sha256: '2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f' }
  return undefined
}

function validActivationPreview(id: string, preview: ExperimentalActivationPreview): boolean {
  const pin = experimentalActivationPin(id)
  return !!pin && !!preview && preview.id === id && typeof preview.buildId === 'string' &&
    /^[a-f0-9]{12}-[0-9]{14}$/.test(preview.buildId) &&
    preview.member === pin.member && preview.size === pin.size && preview.sha256 === pin.sha256
}
export async function reviewExperimentalActivation(id: string): Promise<void> {
  await changeExperimentalActivation(id)
}

export async function revokeExperimentalActivation(id?: string): Promise<void> {
  if (id !== undefined && state.experimentalActivation?.selected !== id) return
  await changeExperimentalActivation()
}

async function changeExperimentalActivation(id?: string): Promise<void> {
  const status = state.experimentalActivation
  if (activationBlocked() || state.experimentalActivationPending || !status ||
      (id !== undefined ? !state.runtimesChecked || state.packages.find(pkg => pkg.id === id)?.status !== 'Verified' || !canEnableExperimental(id) || (status.selected === id && !status.reviewRequired && !state.experimentalActivationErrors[id] && settingValue(experimentalSettingKey(id)!) === 'on')
        : !status.selected && !status.reviewRequired)) return
  const errorId = id ?? status.selected ?? undefined
  const revision = state.updateRevision
  const core = state.config.paths.larpExe
  const reviewedRequest = state.experimentalActivationRequest
  const importedRequest = state.experimentalRuntimeRequest
  const current = () => !activationBlocked() && state.experimentalActivation === status &&
    revision === state.updateRevision && core === state.config.paths.larpExe &&
    reviewedRequest === state.experimentalActivationRequest && importedRequest === state.experimentalRuntimeRequest &&
    (id === undefined || canEnableExperimental(id))
  state.experimentalActivationPending = true
  if (errorId) delete state.experimentalActivationErrors[errorId]
  views.updateChrome()
  let ownsBusy = false
  let request: number | undefined
  let refreshAfterFailure = false
  try {
    let preview: ExperimentalActivationPreview | undefined
    let reviewedGraphics: ExperimentalGraphicsReview | undefined
    if (id !== undefined) {
      const offer = experimentalRuntimeOffer(id)
      if (!offer) return
      reviewedGraphics = await readExperimentalGraphics(id)
      preview = await invoke<ExperimentalActivationPreview>('preview_experimental_activation', { runtimeId: id })
      if (!validActivationPreview(id, preview)) throw new Error(t('Activation status unavailable'))
      if (!current()) {
        setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
        return
      }
      const body = `<p>${esc(offer.detail)}</p>
        <p><bdi dir="ltr">${esc(preview.member)} · ${esc(formatBytes(preview.size))}</bdi></p>
        <p>${tx('Build ID: {0}', preview.buildId)}<br>SHA-256: <bdi dir="ltr">${esc(preview.sha256)}</bdi></p>
        ${status.selected && status.selected !== id ? `<p>${tx('Enabling this component replaces the other selected experimental runtime.')}</p>` : ''}
        <p>${tx('Frame Generation must be Off for this experimental component.')}</p>
        ${offer.links.map(([alias, name]) => `<p><button type="button" class="link-btn" data-link="${esc(alias)}">${alias === 'nr-release' || alias === 'frame-warp-info' ? tx('Read the official release and SDK notices') : tx('Read license: {0}', name)}</button></p>`).join('')}
        <p role="alert"></p>
        <p>${tx('I accept the applicable license terms and the risks of activating this exact experimental runtime.')}</p>
        ${experimentalGraphicsConsent(id, reviewedGraphics)}`
      if (!await confirmAction(t(offer.title), body, t('Accept terms and enable'))) return
    } else {
      if (!await confirmAction(t('Disable experimental runtime consent?'),
        `<p>${tx('Disabling consent keeps downloaded files and does not change graphics settings.')}</p>`, t('Disable'))) return
    }
    if (!current()) {
      setNotice(t('Something changed since the preview, so nothing was changed. Review it again.'), true)
      return
    }
    if (id !== undefined && reviewedGraphics) {
      await recheckExperimentalGraphics(id, reviewedGraphics)
      if (!current()) throw new Error(t('Something changed since the preview, so nothing was changed. Review it again.'))
    }
    state.runtimeBusy = ownsBusy = true
    request = ++state.experimentalActivationRequest
    views.updateChrome()
    const next = preview && id !== undefined
      ? await invoke<ExperimentalActivationStatus>('confirm_experimental_activation', {
          runtimeId: id, buildId: preview.buildId, sha256: preview.sha256, licenseAccepted: true, riskAccepted: true,
        })
      : await invoke<ExperimentalActivationStatus>('revoke_experimental_activation', {})
    if (request !== state.experimentalActivationRequest) return
    if (!validActivationStatus(next) || next.selected !== (id ?? null) || next.reviewRequired) throw new Error(t('Activation status unavailable'))
    state.experimentalActivation = next
    if (id !== undefined && reviewedGraphics) {
      try {
        await enableExperimentalGraphics(id, reviewedGraphics, () => ownsBusy && state.runtimeBusy &&
          request === state.experimentalActivationRequest && state.experimentalActivation === next && !isBusyProcess() && !state.updateInstalling)
      } catch (error) {
        throw new Error(t('Consent saved, but the graphics setting could not be enabled: {0}', String(error)))
      }
    }
    setNotice(id === undefined ? t('Experimental consent disabled. Downloaded files were kept.') :
      t('Experimental consent saved for next Play.') + ' ' + t(experimentalSettingLabel(id)) + ': ' + t('On'))
  } catch (error) {
    if (ownsBusy && request !== state.experimentalActivationRequest) return
    if (errorId) state.experimentalActivationErrors[errorId] = String(error)
    if (ownsBusy) {
      state.experimentalActivation = undefined
      refreshAfterFailure = true
    }
    setNotice(error, true)
  } finally {
    if (ownsBusy) state.runtimeBusy = false
    state.experimentalActivationPending = false
    if (state.tab === 'System') views.renderPane()
    else views.updateChrome()
    if (refreshAfterFailure) await refreshExperimentalActivation(false)
  }
}