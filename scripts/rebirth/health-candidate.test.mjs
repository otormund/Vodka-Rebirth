import test from 'node:test'
import assert from 'node:assert/strict'
import {existsSync,readFileSync} from 'node:fs'
const src=path=>readFileSync(new URL('../../'+path,import.meta.url),'utf8')
const file='launcher/src-tauri/src/updater/health_candidate.rs'
const path=new URL('../../'+file,import.meta.url)
test('health-only dispatch precedes ordinary setup/quickplay and health ACK remains private',()=>{
  const main=src('launcher/src-tauri/src/main.rs')
  const entry=main.split('fn main() {')[1]
  assert.match(entry,/if let Some\(result\) = updater::run_health_requested\(embedded_context\)/)
  assert.ok(entry.indexOf('updater::run_health_requested')<entry.indexOf('tauri::Builder::default()'))
  const health=entry.split('updater::run_health_requested')[1].split('// The inherited Linux shell')[0]
  assert.match(health,/std::process::exit\(2\)/)
  assert.match(health,/return;/)
  const dispatch=main.split('tauri::generate_handler![')[1].split('];')[0]
  assert.doesNotMatch(dispatch,/rebirth_health_ready,|run_health_requested,/)
  assert.match(dispatch,/\binstall_update,/)
})
test('verified candidate uses pending receipt and private isolated window only',()=>{
  assert.ok(existsSync(path),'missing health candidate adapter')
  const health=src(file)
  assert.match(health,/signed_helper::verify_installed_helper/)
  assert.match(health,/public_launch::actual_base/)
  assert.match(health,/health_wire::requested_with_handles/)
  assert.match(health,/new\.json/)
  assert.match(health,/new\.sig/)
  assert.match(health,/verify_manifest\(/)
  assert.match(health,/matches_source_shader_inventory\(\)/)
  assert.match(health,/verify_installed_members\(/)
  assert.doesNotMatch(health,/updates\/current|Config::load\(|setup_launcher\(|instance::enter\(|quick_play::|install_official_runtime\(/)
  assert.match(health,/tauri::Builder::default\(\)/)
  assert.match(health,/\.visible\(false\)/)
  assert.match(health,/\.data_directory\(/)
  assert.match(health,/\.on_navigation\(/)
  assert.match(health,/NewWindowResponse::Deny/)
  assert.match(health,/SetHandleInformation/)
})
test('health frontend runs real signed bundle proof instead of normal main/init',()=>{
  const main=src('launcher/src/main.ts')
  assert.match(main,/runHealthFrontend/)
  assert.match(main,/Object\.hasOwn\(globalThis,\s*HEALTH_MARKER\)/)
  assert.match(main,/else\s*\{\s*void main\(\)\.catch/)
})

test('every native invoke attempt irrevocably closes the single ACK on failure, and timeout shares its guard',()=>{
  const health=src(file)
  assert.match(health,/fn claim_frontend[^]*?let ack = slot\.take\(\)[^]*?let url = url\?[^]*?InvokeBody::Json/)
  const invoke=health.split('.invoke_handler(move |invoke| {')[1].split('.build(context)')[0]
  assert.match(invoke,/bridge\.complete\(webview\.label\(\), webview\.url\(\)\.map_err\(anyhow::Error::from\), invoke\.message\.command\(\), invoke\.message\.payload\(\)\)/)
  assert.match(invoke,/if result\.is_ok\(\) \{ proof_result\.store\(true, Ordering::Release\); \}/)
  const watchdog=health.split('std::thread::sleep(FRONTEND_TIMEOUT);')[1].split('WebviewWindowBuilder::new')[0]
  assert.match(watchdog,/watchdog_bridge\.lock\(\)/)
  assert.match(watchdog,/bridge\.ack\.take\(\)/)
})
