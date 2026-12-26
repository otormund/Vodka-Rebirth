import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { registerHooks } from 'node:module'
import { runInNewContext } from 'node:vm'
import { LAUNCHER_LANGUAGES, setLanguage, t } from '../src/i18n.ts'

registerHooks({
  resolve(specifier, context, next) {
    return next(specifier.startsWith('.') && !specifier.endsWith('.ts') ? specifier + '.ts' : specifier, context)
  },
})

const shell = readFileSync(new URL('../src/shell.ts', import.meta.url), 'utf8')
const css = readFileSync(new URL('../src/redesign.css', import.meta.url), 'utf8')
const header = shell.match(/<header class="top"[\s\S]*?<\/header>/)[0]
const captions = [
  'Official repo', 'Open the official Vodka Rebirth repository on GitHub',
  'Vodka Rebirth community', 'Join the Vodka Rebirth server on Fluxer',
]

function renderHeader() {
  const declarations = shell.match(/^  const (?:websiteTitle|fluxerTitle) = tx\(.+\)$/gm).join(';\n') + ';'
  return runInNewContext(
    declarations + '\n' + '\x60' + header + '\x60', {
      tx: t, brandMark: '', primary: ['Settings', 'Saves', 'Mods', 'System'],
      primaryTab: () => 'Settings', icons: { website: '', fluxer: '', kofi: '' },
    },
  )
}

test('the Rebirth header has only the repository and Fluxer entry points, with no offline badge', async () => {
  globalThis.document = { documentElement: {} }
  await setLanguage('en', null)
  const rendered = renderHeader()
  assert.deepEqual([...rendered.matchAll(/data-link="([^"]+)"/g)].map(match => match[1]), ['website', 'fluxer'])
  assert.doesNotMatch(rendered, /Offline foundation|Ko-fi|vodka\.build|Support VODKA/)
  assert.match(rendered, /<strong dir="ltr">GitHub<\/strong><small>Official repo<\/small>/)
  assert.match(rendered, /<strong>Join Fluxer<\/strong><small>Vodka Rebirth community<\/small>/)
  assert.match(rendered, /aria-label="Open the official Vodka Rebirth repository on GitHub" title="Open the official Vodka Rebirth repository on GitHub"/)
  assert.match(rendered, /aria-label="Join the Vodka Rebirth server on Fluxer" title="Join the Vodka Rebirth server on Fluxer"/)
})

test('header captions and accessible link titles resolve in all 14 translated locales and English', async () => {
  globalThis.document = { documentElement: {} }
  try {
    const locales = LAUNCHER_LANGUAGES.map(([code]) => code).filter(code => code !== 'auto' && code !== 'en')
    assert.equal(locales.length, 14)
    for (const code of locales) {
      const catalog = (await import('../src/locales/' + code + '.ts')).default
      await setLanguage(code, null)
      const rendered = renderHeader()
      for (const caption of captions) {
        assert.ok(catalog[caption]?.trim(), code + ' missing ' + caption)
        assert.equal(t(caption), catalog[caption], code + ' ' + caption)
        assert.ok(rendered.includes(t(caption)), code + ' missing rendered ' + caption)
      }
      assert.match(t(captions[1]), /Vodka Rebirth/)
      assert.match(t(captions[1]), /GitHub/)
      assert.match(t(captions[2]), /Vodka Rebirth/)
      assert.match(t(captions[3]), /Fluxer/)
      assert.match(t(captions[3]), /Vodka Rebirth/)
      assert.deepEqual([...rendered.matchAll(/data-link="([^"]+)"/g)].map(match => match[1]), ['website', 'fluxer'])
    }
  } finally {
    await setLanguage('en', null)
  }
  for (const caption of captions) assert.equal(t(caption), caption)
})

test('header subtitles stay visible until measured compaction requires hiding them', () => {
  assert.equal(/@media \(max-width: 1240px\)\s*\{\s*\.top \.rail-link-text small/.test(css), false)
  assert.match(css, /\.top\.compact-links \.rail-link-text small,\s*\.top\.support-icons \.rail-link:not\(\.website\) \.rail-link-text,\s*\.top\.icon-links \.rail-link-text\s*\{\s*display: none;/)
})
