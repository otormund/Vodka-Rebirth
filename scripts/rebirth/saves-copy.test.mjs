import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
const src = path=>readFileSync(new URL('../../'+path,import.meta.url),'utf8')
test('only explicitly selected copy imports are registered; no obsolete switching IPC',()=>{
  const main=src('launcher/src-tauri/src/main.rs')
  const h=main.split('tauri::generate_handler![')[1].split('];')[0]
  for(const name of ['find_saves','preview_save_import','import_save_slots']) assert.match(h,new RegExp('(?:^|::|\\s)'+name+',','m'),name)
  for(const name of ['check_save_folder','import_saves']) assert.doesNotMatch(h,new RegExp('(?:^|::|\\s)'+name+',','m'),name)
  assert.match(main,/fn find_saves\([^)]*extra: PathBuf[^)]*\)/s)
  assert.match(main,/find_selected_saves\(/)
})
test('preview uses read-only copy comparison and commit checks install lease',()=>{
  const commands=src('launcher/src-tauri/src/save_import/commands.rs')
  const preview=commands.split('fn preview_save_import(')[1].split('#[tauri::command]')[0]
  const commit=commands.split('fn import_save_slots(')[1].split('#[tauri::command]')[0]
  assert.match(preview,/copy_preview\(/)
  assert.doesNotMatch(preview,/check_usable\(|config::data_dir\(/)
  assert.match(commit,/instance::lock_install\(/)
  assert.match(commit,/copy_confirmed\(/)
})
test('copy-only routes accept exact arguments, never a list of old data directories',()=>{
  const gate=src('launcher/src-tauri/src/foundation.rs')
  assert.match(gate,/if matches!\(command, "find_saves" \| "preview_save_import" \| "import_save_slots"\)/)
  assert.match(gate,/save_import::copy_only::request\(/)
  assert.doesNotMatch(gate,/\| "import_save_slots"\s*\| "import_launcher_settings"/)
})
