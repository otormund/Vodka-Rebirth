import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
const src = path=>readFileSync(new URL('../../crates/larp-gpu/src/'+path,import.meta.url),'utf8')
test('public community packages use typed native authorization, not inherited loader paths',()=>{
  const sl=src('streamline.rs')
  assert.match(sl,/pub enum CommunityRequest/)
  assert.match(sl,/pub fn authorize_public_community\(/)
  for(const name of ['load_mfg_unlocker','load_dlss_int8']){
    const loader=sl.split('pub(crate) fn '+name+'()')[1]
    assert.ok(loader.indexOf('crate::rebirth_experimental::is_public()')>=0
      && loader.indexOf('crate::rebirth_experimental::is_public()')<loader.indexOf('std::env::var_os('))
  }
  assert.match(sl,/LOAD_LIBRARY_SEARCH_APPLICATION_DIR\s*\|\s*LOAD_LIBRARY_SEARCH_SYSTEM32/)
})
test('loading one public community interposer is bounded to an actual eligible device before D3D12 creation',()=>{
  const host=src('host.rs').split('fn select_device(')[1].split('fn prefer_discrete')[0]
  const branch=host.indexOf('crate::streamline::public_community_selected()')
  const preload=host.indexOf('crate::streamline::preload_public_community(')
  const create=host.indexOf('checked_device(',preload)
  assert.ok(branch>=0&&preload>branch&&create>preload&&create<host.indexOf('let mut last_error'))
  assert.match(host.substring(create,host.indexOf('let mut last_error')),/GetAdapterLuid\(\)/)
  assert.match(host.substring(create,host.indexOf('let mut last_error')),/return Ok\(/)
})
test('INT8 uses existing mode semantics with managed config and real FG feedback unchanged',()=>{
  const sl=src('streamline.rs')
  assert.match(sl,/fn write_public_int8_ini\(/)
  const writer=sl.split('fn write_public_int8_ini(')[1].split('\nfn ')[0]
  assert.match(writer,/public_ini_text\(/)
  const text=sl.split("fn public_ini_text(")[1].split("\n    fn ")[0]
  assert.match(text,/dlss_int8_ini\(/)
  assert.match(writer,/check_public_config_file\(/)
  assert.doesNotMatch(writer,/std::fs::write/)
  assert.match(sl,/slDLSSGGetState/)
  assert.match(sl,/if on && try_count > 1 \{\s*try_count -= 1/)
  assert.match(src('dlssfg.rs'),/note_streamline\(active_count, continuous, crate::host::last_present_accepted\(\), state\)/)
})
