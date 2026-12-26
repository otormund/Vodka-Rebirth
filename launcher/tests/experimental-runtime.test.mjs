import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'

const names = ['officialRuntimeOffer', 'renderRuntimeBadgeHtml', 'runtimeDot', 'renderRuntimeRow', 'renderRuntimes', 'drawRuntimeProgress',
  'experimentalRuntimeOffers', 'experimentalRuntimeOffer', 'renderExperimentalRuntimes', 'experimentalRuntimeBlocked', 'validExperimentalStatuses', 'validActualRuntimeStatuses', 'runAction',
  'refreshExperimentalRuntimes', 'importExperimentalRuntime', 'downloadExperimentalRuntime', 'transferExperimentalRuntime', 'formatBytes', 'activityText',
  'isActivationExperimental', 'validActivationStatus', 'renderExperimentalActivation', 'refreshExperimentalActivation',
  'reviewExperimentalActivation', 'revokeExperimentalActivation', 'changeExperimentalActivation', 'activationBlocked', 'validActivationPreview', 'experimentalActivationPin', 'activationStatusLabel', 'canEnableExperimental', 'handleProcessStatus', 'experimentalSettingKey', 'experimentalSettingLabel', 'experimentalGraphicsConflict', 'readExperimentalGraphics', 'recheckExperimentalGraphics', 'experimentalGraphicsConsent', 'enableExperimentalGraphics', 'refreshSettings']
const script = launcherScript(statements.filter(n => ts.isFunctionDeclaration(n) && names.includes(n.name.text))
  .map(n => n.getText().replace(/^export /, '')).join('\n'))
const ids = ['dlss-latewarp', 'dlss-nr', 'dlss-nr-compat', 'dlss-int8', 'mfg']
const packageOf = (id, status = 'Verified') => ({ id, title: id, detail: id, folder: id, status, missing: [], mismatched: [] })
const imports = (matched) => ids.map(id => ({ id, state: id === matched ? 'matched' : 'notImported', files: ['runtime.dll'] }))
const signedIds = ['dlss-latewarp', 'dlss-nr', 'dlss-nr-compat']
const activation = (available = false, selected = null, reviewRequired = false, reasons = ['ready', 'unsupportedHardware']) => ({
  available, selected, reviewRequired, lanes: signedIds.map((id, i) => ({
    id, eligible: available && reasons[i] === 'ready', reason: available ? reasons[i] ?? 'unsupportedHardware' : 'releaseRequired',
  })),
})
const activationPreview = id => ({
  id, buildId: 'aabbccddeeff-20261225123456',
  sha256: id === 'dlss-nr-compat' ? 'cdfa6c1ec784867182164c7836f324f087b5c9f374d0c9fe46f54999feabf3ed' : id === 'dlss-nr' ? '2bc19bc09a7b89dd44f73e2ac0108fcc586e2154bdd0830f242f4f040e28789f' : '4cd075c1602458f731480db39c8c84965fb15c36e77c5ecc3304a6c199a893d2',
  size: id === 'dlss-nr-compat' ? 276162560 : id === 'dlss-nr' ? 266424944 : 931952,
  member: id === 'dlss-nr-compat' || id === 'dlss-nr' ? 'nvngx_dlssnr.dll' : 'nvngx_latewarp.dll',
})
const esc = value => String(value).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;')
const t = (message, ...args) => message.replace(/\{(\d+)\}/g, (_, i) => String(args[i]))

function fixture(cap = true) {
  const calls = [], dialogs = [], pickers = [], notices = []
  const packages = [packageOf('dlss'), ...ids.map(id => packageOf(id, 'Missing'))]
  const s = {
    calls, dialogs, pickers, notices, packages, t, tx: (...args) => esc(t(...args)), esc, icons: {},
    boot: { platform: { experimentalRuntimeImport: cap } }, config: { paths: { larpExe: '/current/vodka.exe', dataDir: '/current/data' }, launch: {}, activeProfile: 'Profile 1' },
    values: { frame_generation: 'off', upscaler: 'dlss' }, diskValues: { frame_generation: 'off', upscaler: 'dlss' },
    settingsRequest: 0, pendingSettingWrites: {}, savingCount: 0, settingsLoaded: true, settingsWrites: [], settingsReads: [],
    settingValue(key) { return s.values[key] ?? 'default' }, async flushPendingWrites() {},
    saveTitleSetting(key, value) { s.settingsWrites.push([key, value]); s.diskValues[key] = value; s.values[key] = value },
    tab: 'System', subTab: 'Runtimes', runtimesChecked: true, runtimeRequest: 4,
    experimentalRuntimeRequest: 1, experimentalRuntimeLoading: false, experimentalImportPending: false, experimentalTransferErrors: {}, experimentalActivationErrors: {},
    experimentalActivationRequest: 0, experimentalActivationLoading: false, experimentalActivationPending: false,
    experimentalActivation: activation(),
    experimentalImports: imports(), hardware: { vendorId: 0x10de, arch: 'ada', gpu: 'RTX 4050 Laptop' },
    updateRevision: 2, source: '/local/<runtime>', consent: true,
    selectedRuntimes: () => ({ recommended: packages, optional: [], pending: [], verified: packages.length }),
    larpRootDir: () => '/current', isBusyProcess: () => Boolean(s.starting || s.process?.active),
    updateChrome() {}, renderPane() {}, refreshSettingsViewPreservingFocus() {}, setNotice: (message, error) => notices.push({ message, error }),
    async open(options) { pickers.push(options); return s.source },
    async confirmAction(heading, body, action) { dialogs.push({ heading, body, action }); return s.consent },
    async invoke(command, payload) {
      calls.push([command, payload])
      if (command === 'experimental_runtime_status') return imports()
      if (command === 'experimental_activation_status') return activation()
      if (command === 'preview_experimental_activation') return activationPreview(payload.runtimeId)
      if (command === 'confirm_experimental_activation') return activation(true, payload.runtimeId, false, s.experimentalActivation.lanes.map(lane => lane.reason))
      if (command === 'revoke_experimental_activation') return activation(true)
      if (command === 'import_experimental_runtime' || command === 'download_experimental_runtime') return imports(payload.runtimeId)
      if (command === 'install_experimental_runtime') return s.packages.map(pkg => pkg.id === payload.runtimeId ? { ...pkg, status: 'Verified', missing: [], mismatched: [] } : pkg)
      if (command === 'runtime_status') return { packages: s.packages, mismatch: null }
      throw new Error('Unexpected command: ' + command)
    },
  }
  // IPC fixture keeps an independent disk settings snapshot; native activation
  // transcript assertions remain separate from local settings reads.
  let nativeInvoke = s.invoke
  Object.defineProperty(s, 'invoke', { configurable: true,
    get() { const impl = nativeInvoke; return async (command, payload) => {
      if (command === 'load_settings') { s.settingsReads.push(payload); return { ...s.diskValues } }
      return impl(command, payload)
    } }, set(fn) { nativeInvoke = fn },
  })
  runInNewContext(script, s)
  return s
}


function markInstalled(s, ...installed) {
  s.packages = s.packages.map(pkg => installed.includes(pkg.id)
    ? { ...pkg, status: 'Verified', missing: [], mismatched: [] } : pkg)
}
const card = (s, id) => s.renderExperimentalRuntimes().split('<article').find(row => row.includes('id="package-experimental-' + id + '"'))
const visible = html => html.split('<div popover="auto"')[0]
const menu = html => html.split('<div popover="auto"')[1]
const commands = s => s.calls.map(([command]) => command)
const consentPayload = runtimeId => ({ runtimeId, licenseAccepted: true, riskAccepted: true })

test('original installed integrity semantics: all five are Verified only from actual native statuses, independent of consent or Play', () => {
  for (const id of ids) {
    const s = fixture()
    s.experimentalImports = imports(id)
    s.experimentalActivation = activation(true, 'dlss-latewarp')
    s.process = { active: true, kind: 'play', workingExperimentalRuntime: id }
    assert.match(card(s,id), /data-status="Missing">Not installed/)
    assert.doesNotMatch(card(s,id), /data-status="Verified"|class="dot ok"/)
    s.process = { active: false, kind: 'play' }
    s.experimentalActivation = activation(false)
    s.experimentalImports = undefined
    markInstalled(s, id)
    const html = card(s,id)
    assert.match(html, /data-status="Verified">Verified/)
    assert.match(html, /class="dot ok"/)
    assert.doesNotMatch(visible(html), /data-action="download-experimental-runtime"|review-experimental-activation|role="switch"|Selected for next Play/)
  }
})

test('experimental rows match official badge, dot, single Install/Repair, menu and progress structure', () => {
  const s = fixture()
  s.packages = s.packages.map(pkg => pkg.id === 'dlss-int8'
    ? { ...pkg, status:'Installed', mismatched:['proxy.dll'] } : pkg)
  markInstalled(s, 'mfg')
  for (const id of ids) {
    const html = card(s,id)
    assert.match(html, /class="runtime-row"/)
    assert.match(html, /class="runtime-info"/)
    assert.match(html, /class="runtime-actions" role="group"/)
    assert.match(visible(html), /component-more/)
    assert.match(menu(html), /data-action="import-experimental-runtime"/)
    assert.match(menu(html), /data-open-runtime-folder=/)
    assert.doesNotMatch(visible(html), /data-action="import-experimental-runtime"|role="switch"/)
    assert.match(html, /runtime-progress-slot/)
    if (id === 'mfg') assert.doesNotMatch(visible(html), /data-action="download-experimental-runtime"/)
    else if (id === 'dlss-int8') {
      assert.match(html, /data-status="Installed">Needs repair/)
      assert.match(html, /SHA-256 differs: proxy.dll/)
      assert.match(visible(html), /data-action="download-experimental-runtime"[^>]*>\s*Repair\s*<\/button>/)
    } else assert.match(visible(html), /data-status="Missing">Not installed<\/span>\s*<button[^>]*data-action="download-experimental-runtime"[^>]*>\s*(?:undefined)?Install/)
  }
  assert.match(s.renderRuntimes(), /1\/1 Verified/)
  assert.equal(s.calls.length, 0)
  assert.doesNotMatch(fixture(false).renderExperimentalRuntimes(), /Experimental runtimes/)
})

test('actual checking and unavailable states never show a fabricated Verified badge or redownload an installed package', async () => {
  const s = fixture()
  markInstalled(s,'mfg')
  s.runtimeLoading = true
  assert.match(card(s,'mfg'), /class="component-status"[^>]*data-status="Checking">Checking\.\.\.<\/span>/)
  assert.doesNotMatch(card(s,'mfg'), /class="dot ok"|data-status="Verified"/)
  s.runtimeLoading = false
  await s.downloadExperimentalRuntime('mfg')
  assert.equal(s.calls.length,0)
  s.runtimesChecked = false
  assert.match(card(s,'mfg'), /data-status="Unavailable">Status unavailable/)
  assert.match(visible(card(s,'mfg')), /data-action="download-experimental-runtime"[^>]* disabled/)
})

test('stage status refresh is read-only and cannot erase or create actual installation integrity', async () => {
  const s = fixture()
  markInstalled(s,'mfg')
  await s.refreshExperimentalRuntimes()
  assert.deepEqual(commands(s), ['experimental_runtime_status'])
  assert.match(card(s,'mfg'), /data-status="Verified"/)
  s.invoke = async (command,payload) => { s.calls.push([command,payload]); throw Error('stage unavailable') }
  await s.refreshExperimentalRuntimes()
  assert.equal(s.experimentalImports,undefined)
  assert.match(card(s,'mfg'), /data-status="Verified"/)
  assert.match(card(s,'dlss-nr'), /data-status="Missing"/)
})

test('explicit Install reuses matching staged bytes and trusts only native actual installed response', async () => {
  const s = fixture()
  s.experimentalImports = imports('mfg')
  await s.downloadExperimentalRuntime('mfg')
  assert.deepEqual(JSON.parse(JSON.stringify(s.calls)), [['install_experimental_runtime',consentPayload('mfg')]])
  assert.equal(s.packages.find(pkg => pkg.id === 'mfg').status,'Verified')
  assert.match(card(s,'mfg'), /data-status="Verified">Verified/)
  assert.equal(s.settingsWrites.length,0)
  assert.match(s.dialogs[0].body,/without changing graphics settings/)
  assert.doesNotMatch(s.dialogs[0].body,/Download source:/)
})

test('one explicit Install reviews fixed source and license, downloads then copies each requested component with no settings or activation', async () => {
  const publishers=['skuza-oss/vodka-runtimes','NVIDIAGameWorks/rtx-remix','ShyVortex/dlss-unlocked','sdli1995/dlssg_for_sm86','dashdogy/MFG-Unlocker']
  for(const [i,id] of ids.entries()){
    const s=fixture()
    s.experimentalActivation=activation(true,null,false,['notDownloaded','notDownloaded'])
    await s.runAction('download-experimental-runtime',{dataset:{experimentalRuntime:id}})
    assert.deepEqual(JSON.parse(JSON.stringify(s.calls)), [
      ['download_experimental_runtime',consentPayload(id)], ['install_experimental_runtime',consentPayload(id)],
      ...(signedIds.includes(id)?[['experimental_activation_status',{}]]:[])])
    assert.equal(s.dialogs.length,1)
    assert.ok(s.dialogs[0].body.includes(publishers[i]))
    assert.match(s.dialogs[0].body,/accept the applicable license terms/)
    assert.match(s.dialogs[0].body,/An exact hash match does not establish safety/)
    assert.match(s.dialogs[0].body,/without changing graphics settings/)
    assert.equal(s.dialogs[0].action,'Accept license and install')
    assert.equal(s.experimentalImports.find(row=>row.id===id).state,'matched')
    assert.match(card(s,id), /data-status="Verified">Verified/)
    assert.deepEqual(s.settingsWrites,[])
    assert.ok(!commands(s).includes('confirm_experimental_activation'))
  }
})

test('local Import explicitly stages and installs the exact chosen directory, with one consent',async()=>{
  const s=fixture()
  await s.runAction('import-experimental-runtime',{dataset:{experimentalRuntime:'mfg'}})
  assert.deepEqual(JSON.parse(JSON.stringify(s.calls)),[
    ['import_experimental_runtime',{...consentPayload('mfg'),sourceDir:s.source}],
    ['install_experimental_runtime',consentPayload('mfg')]])
  assert.equal(s.pickers.length,1)
  assert.equal(s.dialogs.length,1)
  assert.ok(s.dialogs[0].body.includes(esc(s.source)))
  assert.match(card(s,'mfg'),/data-status="Verified"/)
  assert.deepEqual(s.settingsWrites,[])
})

test('cancel, invalid ID, absent capability, stale path or busy review never transfers or installs', async()=>{
  for(const mode of ['cancel','invalid','capability','busy','stale','picker']){
    const s=fixture(mode!=='capability')
    if(mode==='cancel')s.consent=false
    if(mode==='busy')s.runtimeBusy=true
    if(mode==='stale')s.confirmAction=async()=>{s.config.paths.larpExe='/other/vodka.exe';return true}
    if(mode==='picker')s.source=undefined
    if(mode==='picker')await s.importExperimentalRuntime('mfg')
    else await s.downloadExperimentalRuntime(mode==='invalid'?'unknown':'mfg')
    assert.equal(s.calls.length,0,mode)
    assert.deepEqual(s.settingsWrites,[],mode)
  }
})

test('download failure preserves meaningful row error and refreshes staged inventory without actual install', async()=>{
  const s=fixture()
  markInstalled(s,'dlss-latewarp')
  s.invoke=async(command,payload)=>{
    s.calls.push([command,payload])
    if(command==='download_experimental_runtime')throw Error('archive verification failed <fixture>')
    if(command==='experimental_runtime_status')return imports()
    if(command==='experimental_activation_status')return activation()
    throw Error('Unexpected IPC')
  }
  await s.downloadExperimentalRuntime('dlss-nr')
  assert.deepEqual(commands(s),['download_experimental_runtime','experimental_runtime_status'])
  assert.match(card(s,'dlss-nr'),/archive verification failed &lt;fixture&gt;/)
  assert.match(card(s,'dlss-nr'),/data-status="Missing"/)
  assert.match(card(s,'dlss-latewarp'),/data-status="Verified"/)
  assert.equal(s.runtimeBusy,false)
})

test('actual install failure retains matching staged bytes, rechecks actual status, and never paints Verified', async()=>{
  const s=fixture()
  s.invoke=async(command,payload)=>{
    s.calls.push([command,payload])
    if(command==='download_experimental_runtime')return imports('mfg')
    if(command==='install_experimental_runtime')throw Error('actual copy failed')
    if(command==='runtime_status')return {packages:s.packages,mismatch:null}
    throw Error('Unexpected IPC')
  }
  await s.downloadExperimentalRuntime('mfg')
  assert.deepEqual(commands(s),['download_experimental_runtime','install_experimental_runtime','runtime_status'])
  assert.equal(s.experimentalImports.find(row=>row.id==='mfg').state,'matched')
  assert.match(card(s,'mfg'),/data-status="Missing"/)
  assert.match(card(s,'mfg'),/actual copy failed/)
  assert.equal(s.runtimeBusy,false)
})

test('malformed actual reply or non-Verified installed result cannot be treated as verified', async()=>{
  for(const mode of ['malformed','missing']){
    const s=fixture()
    s.experimentalImports=imports('mfg')
    s.invoke=async(command,payload)=>{
      s.calls.push([command,payload])
      if(command==='install_experimental_runtime')return mode==='malformed'?[{id:'mfg',status:'Verified'}]:s.packages
      if(command==='runtime_status')return {packages:s.packages,mismatch:null}
      throw Error('Unexpected IPC')
    }
    await s.downloadExperimentalRuntime('mfg')
    assert.match(card(s,'mfg'),/data-status="Missing"/)
    assert.doesNotMatch(card(s,'mfg'),/data-status="Verified"/)
    assert.match(card(s,'mfg'),/Status unavailable/)
  }
})

test('superseded transfer result cannot copy or erase newer staged inventory', async()=>{
  const s=fixture(), reply=Promise.withResolvers()
  s.invoke=async(command,payload)=>{s.calls.push([command,payload]);return reply.promise}
  const pending=s.downloadExperimentalRuntime('mfg')
  await new Promise(resolve=>setImmediate(resolve))
  const newer=imports('dlss-nr')
  s.experimentalRuntimeRequest++
  s.experimentalImports=newer
  reply.resolve(imports('mfg'))
  await pending
  assert.equal(s.experimentalImports,newer)
  assert.deepEqual(commands(s),['download_experimental_runtime'])
  assert.equal(s.runtimeBusy,false)
})

test('download and actual copy keep owned real-byte progress, no invented percentage, and clear on completion', async()=>{
  const s=fixture(), downloaded=Promise.withResolvers(), installed=Promise.withResolvers()
  s.invoke=async(command,payload)=>{
    s.calls.push([command,payload])
    if(command==='download_experimental_runtime')return downloaded.promise
    if(command==='install_experimental_runtime')return installed.promise
    throw Error('Unexpected IPC')
  }
  const pending=s.downloadExperimentalRuntime('mfg')
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(s.runtimeBusy,true)
  assert.equal(s.experimentalDownloadId,'mfg')
  assert.equal(s.runtimeProgress.id,'mfg')
  assert.equal(s.runtimeProgress.total,null)
  assert.match(card(s,'mfg'),/data-status="Downloading"/)
  assert.doesNotMatch(card(s,'mfg'),/Downloading[^<]*\d+%/)
  downloaded.resolve(imports('mfg'))
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(s.runtimeBusy,true)
  assert.equal(s.experimentalDownloadId,undefined)
  assert.equal(s.runtimeProgress.id,'mfg')
  assert.match(s.runtimeProgress.message,/Installing/)
  installed.resolve(s.packages.map(pkg=>pkg.id==='mfg'?{...pkg,status:'Verified',missing:[],mismatched:[]}:pkg))
  await pending
  assert.equal(s.runtimeBusy,false)
  assert.equal(s.runtimeProgress,undefined)
  assert.match(card(s,'mfg'),/data-status="Verified"/)
})

test('native experimental progress renders real bytes and does not override idle installed integrity',()=>{
  const s=fixture(), id='dlss-nr', domId='experimental-'+id
  const nodes=Object.fromEntries(['progress-','badge-','rt-dot-','progress-label-','progress-pct-','progress-track-','progress-fill-'].map(prefix=>[prefix+domId,{style:{},dataset:{},classList:{toggle(){}}}]))
  s.el=key=>nodes[key];s.backendText=String;s.runtimeBusy=true;s.experimentalImportPending=true
  s.runtimeProgress={id,message:'Installing verified local files',bytes:50,total:100}
  s.drawRuntimeProgress()
  assert.equal(nodes['progress-'+domId].hidden,false)
  assert.equal(nodes['progress-pct-'+domId].textContent,'50%')
  assert.equal(nodes['progress-fill-'+domId].style.width,'50%')
  s.runtimeProgress=undefined;s.runtimeBusy=false
  nodes['badge-'+domId].dataset.status='Verified'
  s.drawRuntimeProgress()
  assert.equal(nodes['progress-'+domId].hidden,true)
  assert.equal(nodes['badge-'+domId].dataset.status,'Verified')
})

test('signed activation is separate and only installed eligible signed lane has Enable in compact menu', async()=>{
  const s=fixture()
  markInstalled(s,'dlss-latewarp','dlss-nr','mfg')
  s.experimentalActivation=activation(true)
  assert.match(menu(card(s,'dlss-latewarp')),/data-action="review-experimental-activation"/)
  assert.doesNotMatch(visible(card(s,'dlss-latewarp')),/review-experimental-activation|download-experimental-runtime/)
  assert.doesNotMatch(menu(card(s,'dlss-nr')),/review-experimental-activation/)
  assert.doesNotMatch(menu(card(s,'mfg')),/review-experimental-activation/)
  assert.match(card(s,'dlss-nr'),/Not supported on this GPU/)
  s.experimentalActivation=activation(false)
  assert.doesNotMatch(menu(card(s,'dlss-latewarp')),/review-experimental-activation/)
  assert.match(card(s,'dlss-latewarp'),/data-status="Verified"/)
  assert.equal(s.calls.length,0)
})

test('explicit Enable rechecks exact signed member and saves only one compatible graphics setting',async()=>{
  const s=fixture()
  markInstalled(s,'dlss-latewarp');s.experimentalImports=imports('dlss-latewarp')
  s.experimentalActivation=activation(true)
  Object.assign(s.diskValues,{frame_warp:'off',texture_detail:'full'});s.values={...s.diskValues}
  await s.runAction('review-experimental-activation',{dataset:{experimentalActivation:'dlss-latewarp'}})
  const p=activationPreview('dlss-latewarp')
  assert.deepEqual(JSON.parse(JSON.stringify(s.calls)),[
    ['preview_experimental_activation',{runtimeId:'dlss-latewarp'}],
    ['confirm_experimental_activation',{runtimeId:'dlss-latewarp',buildId:p.buildId,sha256:p.sha256,licenseAccepted:true,riskAccepted:true}]])
  assert.match(s.dialogs[0].body,/Frame Generation and the upscaler are unchanged/)
  assert.ok(s.dialogs[0].body.includes(p.sha256))
  assert.deepEqual(s.settingsWrites,[['frame_warp','on']])
  assert.equal(s.diskValues.texture_detail,'full')
  assert.equal(s.diskValues.frame_generation,'off')
  assert.match(card(s,'dlss-latewarp'),/data-status="Verified"/)
  assert.match(menu(card(s,'dlss-latewarp')),/revoke-experimental-activation/)
})

test('NR Enable writes only Neural Rendering, no redundant write when On',async()=>{
  for(const before of ['on','off']){
    const s=fixture()
    markInstalled(s,'dlss-nr');s.experimentalImports=imports('dlss-nr')
    s.experimentalActivation=activation(true,null,false,['ready','ready'])
    Object.assign(s.diskValues,{neural_rendering:before,frame_warp:'off',texture_detail:'full'});s.values={...s.diskValues}
    await s.reviewExperimentalActivation('dlss-nr')
    assert.deepEqual(s.settingsWrites,before==='on'?[]:[['neural_rendering','on']])
    assert.equal(s.diskValues.frame_warp,'off')
    assert.equal(s.diskValues.texture_detail,'full')
    assert.equal(s.experimentalActivation.selected,'dlss-nr')
  }
})

test('uninstalled, unsigned, incompatible, corrupt preview and cancelled Enable never confirms or edits graphics',async()=>{
  for(const mode of ['uninstalled','community','hardware','debug','invalid','cancel','stale']){
    const s=fixture()
    const id=mode==='community'?'mfg':mode==='hardware'?'dlss-nr':'dlss-latewarp'
    if(mode!=='uninstalled')markInstalled(s,id)
    s.experimentalImports=imports(id)
    s.experimentalActivation=mode==='debug'?activation():activation(true)
    if(mode==='cancel')s.consent=false
    if(mode==='stale')s.confirmAction=async()=>{s.updateRevision++;return true}
    if(mode==='invalid')s.invoke=async(command,payload)=>{
      s.calls.push([command,payload])
      if(command==='preview_experimental_activation')return {...activationPreview(id),sha256:'f'.repeat(64)}
      throw Error('Unexpected IPC')
    }
    await s.reviewExperimentalActivation(id)
    assert.ok(!commands(s).includes('confirm_experimental_activation'),mode)
    assert.deepEqual(s.settingsWrites,[],mode)
  }
})

test('explicit Enable refuses FG or upscaler conflict without changing installed integrity', async()=>{
  for(const [fg,up,reason] of [['2x','dlss',/Frame Generation must be Off/],['off','off',/Choose DLSS, FSR or XeSS/]]){
    const s=fixture();markInstalled(s,'dlss-latewarp')
    s.experimentalImports=imports('dlss-latewarp');s.experimentalActivation=activation(true)
    Object.assign(s.diskValues,{frame_generation:fg,upscaler:up,frame_warp:'off'});s.values={...s.diskValues}
    await s.reviewExperimentalActivation('dlss-latewarp')
    assert.ok(!commands(s).includes('confirm_experimental_activation'))
    assert.deepEqual(s.settingsWrites,[])
    assert.match(card(s,'dlss-latewarp'),reason)
    assert.match(card(s,'dlss-latewarp'),/data-status="Verified"/)
  }
})

test('changed FG during explicit activation review prevents selection',async()=>{
  const s=fixture();markInstalled(s,'dlss-latewarp')
  s.experimentalImports=imports('dlss-latewarp');s.experimentalActivation=activation(true)
  s.confirmAction=async()=>{s.diskValues.frame_generation='2x';return true}
  await s.reviewExperimentalActivation('dlss-latewarp')
  assert.ok(!commands(s).includes('confirm_experimental_activation'))
  assert.deepEqual(s.settingsWrites,[])
  assert.match(card(s,'dlss-latewarp'),/Frame Generation must be Off/)
})

test('explicit Enable persistence failure leaves actual installed Verified and displays activation-specific error',async()=>{
  const s=fixture();markInstalled(s,'dlss-latewarp')
  s.experimentalImports=imports('dlss-latewarp');s.experimentalActivation=activation(true)
  let selected=null
  s.invoke=async(command,payload)=>{
    s.calls.push([command,payload])
    if(command==='preview_experimental_activation')return activationPreview('dlss-latewarp')
    if(command==='confirm_experimental_activation'){selected=payload.runtimeId;return activation(true,selected)}
    if(command==='experimental_activation_status')return activation(true,selected)
    throw Error('Unexpected IPC')
  }
  s.saveTitleSetting=(key,value)=>{s.settingsWrites.push([key,value]);s.values[key]=value}
  await s.reviewExperimentalActivation('dlss-latewarp')
  assert.notEqual(s.diskValues.frame_warp,'on')
  assert.match(card(s,'dlss-latewarp'),/data-status="Verified"/)
  assert.match(card(s,'dlss-latewarp'),/Consent saved, but the graphics setting could not be enabled/)
  assert.match(menu(card(s,'dlss-latewarp')),/review-experimental-activation/)
})

test('revoke is explicit, rejects another row, and does not change installed status or saved graphics',async()=>{
  const s=fixture();markInstalled(s,'dlss-latewarp')
  s.experimentalImports=imports('dlss-latewarp');s.experimentalActivation=activation(true,'dlss-latewarp')
  s.diskValues.frame_warp=s.values.frame_warp='on'
  await s.runAction('revoke-experimental-activation',{dataset:{experimentalActivation:'dlss-nr'}})
  assert.equal(s.calls.length,0)
  s.consent=false
  await s.runAction('revoke-experimental-activation',{dataset:{experimentalActivation:'dlss-latewarp'}})
  assert.equal(s.calls.length,0)
  s.consent=true
  await s.runAction('revoke-experimental-activation',{dataset:{experimentalActivation:'dlss-latewarp'}})
  assert.deepEqual(JSON.parse(JSON.stringify(s.calls)),[['revoke_experimental_activation',{}]])
  assert.match(card(s,'dlss-latewarp'),/data-status="Verified"/)
  assert.deepEqual(s.settingsWrites,[])
  assert.equal(s.diskValues.frame_warp,'on')
})

test('F10 settings refresh updates the compact Enable control but never installed integrity',async()=>{
  const s=fixture();markInstalled(s,'dlss-latewarp')
  s.experimentalImports=imports('dlss-latewarp');s.experimentalActivation=activation(true,'dlss-latewarp')
  s.values.frame_warp='on';s.diskValues.frame_warp='off'
  const rendered=[];s.renderPane=()=>rendered.push(s.renderExperimentalRuntimes())
  await s.refreshSettings()
  assert.equal(s.values.frame_warp,'off')
  assert.equal(rendered.length,1)
  assert.match(rendered[0],/data-status="Verified"/)
  assert.match(rendered[0],/data-action="review-experimental-activation"/)
  await s.refreshSettings()
  assert.equal(rendered.length,1)
})

test('Checking status uses the same green token as a verified runtime without claiming Verified', () => {
  const css = readFileSync(new URL('../src/pages/system.css', import.meta.url), 'utf8')
  assert.match(css, /\.component-status\[data-status="Verified"\][^{]*\.component-status\[data-status="Checking"\][^{]*\{\s*color:\s*var\(--ok\)/)
})
test('installed openNR uses the exact RTX20/30/40 activation lane and one explicit neural setting', async () => {
  const id = 'dlss-nr-compat'
  const s = fixture()
  markInstalled(s, id)
  s.experimentalImports = imports(id)
  s.experimentalActivation = activation(true, null, false, ['ready', 'unsupportedHardware', 'ready'])
  assert.match(menu(card(s,id)), /review-experimental-activation[^>]*data-experimental-activation="dlss-nr-compat"/s)
  await s.reviewExperimentalActivation(id)
  assert.match(s.dialogs[0].body, /Unsigned community model/)
  assert.match(s.dialogs[0].body, /cdfa6c1ec784867182164c7836f324f087b5c9f374d0c9fe46f54999feabf3ed/)
  assert.equal(s.experimentalActivation.selected, id)
  assert.deepEqual(s.settingsWrites, [['neural_rendering', 'on']])
  assert.equal(s.diskValues.frame_generation, 'off')
  assert.match(card(s,id), /data-status="Verified">Verified/)
  assert.ok(!commands(s).includes('download_experimental_runtime'))
  const conflict = fixture()
  markInstalled(conflict, id)
  conflict.experimentalActivation = activation(true, null, false, ['ready', 'unsupportedHardware', 'ready'])
  conflict.diskValues.frame_generation = '2x'
  await conflict.reviewExperimentalActivation(id)
  assert.ok(!commands(conflict).includes('confirm_experimental_activation'))
  assert.deepEqual(conflict.settingsWrites, [])
})
