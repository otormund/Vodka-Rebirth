import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
const src=p=>readFileSync(new URL('../../'+p,import.meta.url),'utf8')
test('only explicit state folder selection registers a new dedicated path',()=>{
  const main=src('launcher/src-tauri/src/main.rs'), gate=src('launcher/src-tauri/src/foundation.rs')
  const select=main.split('fn select_state_root(')[1].split('#[tauri::command]')[0]
  assert.match(select,/!confirmed/); assert.match(select,/begin_operation/); assert.match(select,/runner\.busy/)
  assert.match(select,/actual_base\(\)/); assert.match(select,/expected_path/)
  assert.match(select,/register_state_root/); assert.match(select,/save_state_selection/)
  assert.ok(select.indexOf('register_state_root')<select.indexOf('save_state_selection'))
  assert.match(gate,/command=="select_state_root"/); assert.match(gate,/map\.len\(\)==4|m\.len\(\)==4/)
  const saved=main.split('fn save_config(')[1].split('#[tauri::command]')[0]
  assert.match(saved,/require_active_paths/); assert.doesNotMatch(saved,/register_state_root/)
})
test('ownership registry and marker are verified and held by public Play and Prepare only for alternate roots',()=>{
  const policy=src('crates/larp-core/src/rebirth_state.rs').split('#[cfg(all(test,windows))]')[0]
  assert.match(policy,/require_empty/); assert.match(policy,/create_new\(true\)/); assert.match(policy,/read_registration/)
  assert.doesNotMatch(policy,/fs::copy\(|remove_dir_all\(/)
  const core=src('apps/larp/src/public_launch.rs'), runner=src('launcher/src-tauri/src/process/runner.rs')
  assert.match(core,/pin_state_pair/); assert.match(core,/enable_public_state_write_guard/); assert.match(core,/_state_pins/)
  assert.match(runner,/pin_state_pair/); assert.match(runner,/_registered_state_pins=state_pins/)
  const write=src('crates/larp-hle/src/modules/files/playtest.rs')
  assert.match(write,/enable_playtest_write_guard/); assert.match(write,/enable_public_state_write_guard/); assert.match(write,/STATE_MARKER/)
})
test('selected data and cache controls stay scoped, and stale save mutations do not target former roots',()=>{
  const config=src('launcher/src-tauri/src/config.rs'), main=src('launcher/src-tauri/src/main.rs')
  assert.match(config,/active\.data_dir==requested/); assert.match(main,/active_data_dir\(&state.base,&data_dir\)/)
  const binding=src('launcher/src-tauri/src/bindings.rs');assert.match(binding,/state_path\(&base,"data",Some\(data_dir\)\)/)
  const saves=src('launcher/src-tauri/src/save_import/commands.rs');assert.match(saves,/active_data_dir\(&base,&preview.data_dir\)/)
  assert.equal((saves.match(/active_data_dir\(&base,&data_dir\)/g)||[]).length,2)
  const env=src('launcher/src-tauri/src/process/public_launch.rs');assert.match(env,/cache\.join\("temp"\)/)
})
