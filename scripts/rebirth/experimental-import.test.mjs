import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
const read = path => readFileSync(new URL('../../' + path, import.meta.url), 'utf8')
const main = read('launcher/src-tauri/src/main.rs')
const gate = read('launcher/src-tauri/src/foundation.rs')
test('experimental imports have separate explicit consent IPC and never register the legacy arbitrary downloader', () => {
  const handlers=main.split('tauri::generate_handler![')[1].split('];')[0]
  assert.match(handlers, /\bexperimental_runtime_status,/)
  assert.match(handlers, /\bimport_experimental_runtime,/)
  assert.doesNotMatch(handlers, /\b(?:install_runtimes|import_runtime|begin_runtime_batch),/)
  assert.ok(gate.includes('if command == "import_experimental_runtime"'))
  const body=gate.split('if command == "import_experimental_runtime"')[1].split('\n    if ')[0]
  assert.match(body,/map\.len\(\) == 4/)
  for(const field of ['runtimeId','sourceDir','licenseAccepted','riskAccepted']) assert.ok(body.includes('"'+field+'"'),field)
})
test('experimental package storage and local-copy path remain inert', () => {
  const module=read('launcher/src-tauri/src/runtimes/rebirth_experimental.rs')
  assert.match(module, /experimental-runtimes/)
  assert.doesNotMatch(module, /reqwest|https?:\/\/|LoadLibrary|Command::new|\.send\(\)/)
  assert.match(module, /fixed_drive/)
  assert.match(module, /FILE_FLAG_OPEN_REPARSE_POINT/)
  assert.match(module, /new_stage/)
  assert.match(module, /move_to/)
  assert.ok(!module.split('#[cfg(test)]')[0].includes('join("install")'), 'Imported experimental files must not enter runtime install directory')
})
test('manual experimental download and install accept only named component and two explicit confirmations', () => {
  const handlers=main.split('tauri::generate_handler![')[1].split('];')[0]
  assert.match(handlers, /\bdownload_experimental_runtime,/)
  assert.match(handlers, /\binstall_experimental_runtime,/)
  const exactGate='if matches!(command, "download_experimental_runtime" | "install_experimental_runtime")'
  assert.ok(gate.includes(exactGate))
  const body=gate.split(exactGate)[1].split('\n    if ')[0]
  assert.match(body,/map\.len\(\) == 3/)
  for(const field of ['runtimeId','licenseAccepted','riskAccepted']) assert.ok(body.includes('"'+field+'"'),field)
  assert.match(body,/payload\.get\("licenseAccepted"\)\.and_then\(\|v\|\s*v\.as_bool\(\)\) == Some\(true\)/)
  assert.match(body,/payload\.get\("riskAccepted"\)\.and_then\(\|v\|\s*v\.as_bool\(\)\) == Some\(true\)/)
  assert.match(body,/experimental_id\(id\)/)
  const worker=main.split('async fn download_experimental_runtime(')[1].split('#[tauri::command]')[0]
  assert.match(worker,/license_accepted && risk_accepted/)
  assert.match(worker,/rebirth_experimental::download/)
  assert.doesNotMatch(worker,/automatic|install_runtimes/)
  const install=main.split('async fn install_experimental_runtime(')[1].split('#[tauri::command]')[0]
  assert.match(install,/!license_accepted \|\| !risk_accepted \|\| !runtimes::experimental_id/)
  assert.match(install,/change_local_install/)
  assert.match(install,/rebirth_experimental::install/)
  assert.doesNotMatch(install,/automatic|install_runtimes|source_dir|rebirth_experimental::download/)
})
test('manual experimental transport is pinned, bounded and shares inert publication without legacy activation', () => {
  const local = read('launcher/src-tauri/src/runtimes/rebirth_experimental.rs')
  assert.match(local, /pub\(crate\) use download::download/)
  const transport = read('launcher/src-tauri/src/runtimes/rebirth_experimental_download.rs')
  for (const value of ['931_952','557_087_446','745_405_590','145_644_848','5_365_303']) assert.ok(transport.includes(value),value)
  assert.match(transport,/https_only\(true\)\.no_proxy\(\)\.redirect\(Policy::none\(\)\)/)
  assert.match(transport,/OpenedArchive::open\(/)
  assert.match(transport,/publish_guarded\(/)
  assert.doesNotMatch(transport.split('#[cfg(test)]')[0],/LoadLibrary|Command::new|join\("install"\)|install_runtimes|import_runtime\(/)
})

test('official RTX Remix NR archive selects the exact root member, not the installed runtime path', () => {
  const transport = read('launcher/src-tauri/src/runtimes/rebirth_experimental_download.rs')
  const mapping = transport.split('fn download_members(')[1].split('fn approved_initial(')[0]
  assert.match(mapping,/members\[0\]\.member\.in_archive = "nvngx_dlssnr\.dll";/)
  assert.doesNotMatch(mapping,/in_archive = "runtime\/nvngx_dlssnr\.dll"/)
})