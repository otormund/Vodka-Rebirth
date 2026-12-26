import test from 'node:test'
import assert from 'node:assert/strict'
import * as build from './build.mjs'

const commit = '123456789abcdef0123456789abcdef0123456789'
const id = '123456789abc-20261225180000'

test('a Release recipe accepts only an explicit canonical build identity', () => {
  assert.equal(build.parseArgs(['release','--build-id',id]).buildId, id)
  for (const args of [['release'], ['release','--build-id','dev'], ['release','--build-id','bad'], ['debug','--build-id',id], ['check','--build-id',id], ['release','--build-id',id,'--build-id',id]]) {
    assert.throws(() => build.parseArgs(args), /build|argument/i, args.join(' '))
  }
})

test('build identity is tied to the clean source commit and release signing pin', () => {
  assert.equal(typeof build.releaseBuildId, 'function')
  const source = { commit, dirty: false }
  const key = 'ab'.repeat(32)
  assert.equal(build.releaseBuildId('release', id, source, key), id)
  assert.equal(build.releaseBuildId('debug', undefined, {...source,dirty: true}, ''), 'dev')
  for (const [candidate, state, pin] of [
    [id, {...source,dirty:true}, key], ['ffffffffffff-20261225180000',source,key],
    [id,source,''], [id,source,'00'.repeat(32)], [id,source,'AB'.repeat(32)],
    ['123456789abc-20261325180000',source,key],
  ]) assert.throws(() => build.releaseBuildId('release',candidate,state,pin))
})

test('release binary must contain the exact paired build stamp', () => {
  assert.equal(typeof build.verifyReleaseStamp, 'function')
  const stamp = Buffer.from('MZ..VODKA-BUILD-ID:' + id + ';..')
  assert.doesNotThrow(() => build.verifyReleaseStamp(stamp, id))
  assert.throws(() => build.verifyReleaseStamp(Buffer.from('MZ..VODKA-BUILD-ID:dev;'), id))
  assert.throws(() => build.verifyReleaseStamp(Buffer.from('MZ..VODKA-BUILD-ID:' + id + 'x;'), id))
})

test('launcher and core use the same release-only neutral checkout gate before build writes', async () => {
  const core=await import('./core-build.mjs');
  assert.equal(typeof build.requireNeutralCheckoutPath,'function');
  assert.equal(core.requireNeutralCheckoutPath,build.requireNeutralCheckoutPath);
  assert.equal(build.requireNeutralCheckoutPath('C:\\RebirthRelease\\Vodka-Rebirth','C:\\Windows'),'C:\\RebirthRelease\\Vodka-Rebirth');
  assert.throws(()=>build.requireNeutralCheckoutPath('C:\\Users\\Author\\Vodka-Rebirth','C:\\Windows'));
  const {readFileSync}=await import('node:fs');
  const run=readFileSync(new URL('./build.mjs',import.meta.url),'utf8').split('function run(')[1];
  const gate=run.indexOf('if(mode===\'release\')requireNeutralCheckoutPath(');
  assert.ok(gate>=0&&gate<run.indexOf('mkdirSync(target)'), 'only release checks neutral path before any target writes');
})