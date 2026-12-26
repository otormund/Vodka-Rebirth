import assert from 'node:assert/strict'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'
import { t } from '../src/i18n.ts'

const names = ['reviewNvProfile', 'runSetupAction', 'nvProfileBody', 'nvProfileOutcome', 'renderSetupRow', 'isBulkSetupFix', 'esc', 'tx']
const functions = statements.filter(n => ts.isFunctionDeclaration(n) && names.includes(n.name.text))
assert.equal(functions.length, names.length)
const hex = statements.find(n => ts.isVariableStatement(n) && n.getText().startsWith('const hex = (value: number): string'))
assert.ok(hex)
const script = launcherScript([hex, ...functions].map(n => n.getText().replace(/^export /, '')).join('\n'))
const token = 'a'.repeat(64)

function fixture() {
  const calls = []
  const confirmations = []
  const notices = []
  const preview = {token, app: 'vodka.exe', exe: 'C:/Rebirth/vodka.exe', profile: 'larp', applications: 2,
    predefined: false, action: 'existingApplication', association: 'vodka.exe', previous: 0x12345, value: 0x40012345,
    needsChange: true}
  const check = {id:'nvprofile',title:'NVIDIA profile',detail:'Not checked',status:'info',fix:null,review:null,restore:false}
  const s = {calls, confirmations, notices, preview, config:{paths:{larpExe:preview.exe}},setupChecks:[check],setupResults:{},
    setupRevision:0,updateRevision:0,tab:'System', process:{active:false}, t, backendText:String,
    renderPane(){},updateChrome(){},renderSetupGuide(){return ''},getLanguage:()=> 'en',
    icons:{refresh:'',search:'',revert:''}, isBusyProcess(){return !!s.process.active},
    setNotice(message,error=false){notices.push([message,error])},
    async confirmAction(heading,body,action){confirmations.push({heading,body,action});return true},
    async invoke(command,args){calls.push([command,JSON.parse(JSON.stringify(args))]);
      return command==='nv_profile_preview'? preview : {status:'applied',code:null,step:null}}
  }
  runInNewContext(script,s)
  return s
}

const click = s => s.runSetupAction('setup-review',{dataset:{fix:'nvprofile'}})

test('NVIDIA Health review is not a bulk or legacy fix, and applies only after exact explicit confirmation',async()=>{
  const s=fixture()
  const html=s.renderSetupRow(s.setupChecks[0])
  assert.match(html,/data-action="setup-review" data-fix="nvprofile"/)
  assert.match(html,/Apply NVIDIA profile/)
  assert.doesNotMatch(html,/data-action="setup-(fix|restore)"/)
  assert.equal(s.setupChecks.filter(s.isBulkSetupFix).length,0)
  await s.runSetupAction('setup-fix',{dataset:{fix:'nvprofile'}})
  await s.runSetupAction('setup-restore',{dataset:{fix:'nvprofile'}})
  assert.equal(s.calls.length,0)
  await click(s)
  assert.equal(s.confirmations.length,1)
  assert.match(s.confirmations[0].body,/0x00012345/)
  assert.match(s.confirmations[0].body,/0x40012345/)
  assert.match(s.confirmations[0].body,/Other VODKA forks.*vodka\.exe/)
  assert.deepEqual(s.calls,[['nv_profile_preview',{}],['nv_profile_apply',{token,acceptedRisk:true}]])
  assert.match(s.setupResults.nvprofile,/applied and verified/)
  assert.equal(s.notices.at(-1)[1],false)
  assert.equal(s.setupBusy,null)
})

test('cancel and already set never invoke NVIDIA apply',async()=>{
  const cancel=fixture()
  cancel.confirmAction=async()=>false
  await click(cancel)
  assert.deepEqual(cancel.calls,[['nv_profile_preview',{}]])
  const existing=fixture()
  existing.preview.needsChange=false
  await click(existing)
  assert.deepEqual(existing.calls,[['nv_profile_preview',{}]])
  assert.equal(existing.confirmations.length,0)
  assert.match(existing.setupResults.nvprofile,/already set/)
})

test('active process, changed core or changed operation after preview do not authorize driver writes',async()=>{
  const active=fixture();active.process.active=true
  await click(active)
  assert.equal(active.calls.length,0)
  const changed=fixture()
  changed.confirmAction=async()=>{changed.config.paths.larpExe='C:/Other/vodka.exe';return true}
  await click(changed)
  assert.deepEqual(changed.calls,[['nv_profile_preview',{}]])
  assert.equal(changed.notices.at(-1)[1],true)
  const started=fixture()
  started.confirmAction=async()=>{started.process.active=true;return true}
  await click(started)
  assert.deepEqual(started.calls,[['nv_profile_preview',{}]])
  assert.equal(started.notices.at(-1)[1],true)
})

test('profile creation and shared driver risk are explicit, untrusted profile strings are escaped',()=>{
  const s=fixture()
  const html=s.nvProfileBody({...s.preview,action:'createProfile',association:null,profile:'<foreign>',exe:'<path>',previous:null})
  assert.match(html,/Create the original larp profile and add vodka\.exe/)
  assert.match(html,/&lt;foreign&gt;/)
  assert.match(html,/&lt;path&gt;/)
  assert.match(html,/Not present \(treated as 0\)/)
  assert.doesNotMatch(html,/<foreign>|<path>/)
})

test('administrator, stale and uncertain save results do not claim success or request automatic elevation',()=>{
  const s=fixture()
  const admin=s.nvProfileOutcome({status:'administratorRequired',code:-137,step:'SetSetting'})
  assert.equal(admin.error,true)
  assert.match(admin.text,/reopen it as administrator to review and retry/)
  for (const status of ['stale','verifyUnknown','failed']) assert.equal(s.nvProfileOutcome({status,code:-1,step:'test'}).error,true)
})
