import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
const src=p=>readFileSync(new URL('../../'+p,import.meta.url),'utf8')
test('download transport is explicitly selected; metadata check and history remain authentication-only',()=>{
  const github=src('launcher/src-tauri/src/updater/github.rs')
  for(const fn of ['check_authenticated','previous_authenticated','confirm_authenticated']){
    const body=github.split('fn '+fn+'(')[1].split('\n}')[0]
    assert.match(body,/small_asset\(/)
    assert.doesNotMatch(body,/archive_asset\(|download_selected\(|download_initial_exact\(/)
  }
  const bridge=src('launcher/src-tauri/src/updater/github_download.rs')
  assert.match(bridge,/fn download_selected\(/)
  assert.match(bridge,/pinned_key\(\)\?/)
  assert.match(bridge,/fn download_initial_exact\([^)]*PinnedHelper/s)
  assert.match(bridge,/helper\.descriptor\(\)\.tag\(\)/)
  assert.match(bridge,/InitialConsent::Confirmed/)
  assert.match(bridge,/validate_archive\(/)
  const h=src('launcher/src-tauri/src/main.rs').split('tauri::generate_handler![')[1].split('];')[0]
  assert.doesNotMatch(h,/download_selected,|download_initial_exact,|install_and_restart,/)
  assert.match(h,/\binstall_update,/)
})
test('helper current receipt verifier authenticates before parsing a canonical signed tag',()=>{
  const signed=src('launcher/src-tauri/src/updater/signed.rs')
  assert.match(signed,/fn verify_current_receipt\([^)]*\)[^{]*\{\s*verify_manifest_context\(raw, sig, key, None, None\)/s)
  const context=signed.split('fn verify_manifest_context(')[1].split('\n}')[0]
  assert.ok(context.indexOf('.verify(raw, sig)')>=0 && context.indexOf('.verify(raw, sig)')<context.indexOf('serde_json::from_slice(raw)'))
  assert.match(context,/release_version\(&manifest\.tag\)\?/)
  assert.match(context,/tag\.is_none_or\(/)
})
