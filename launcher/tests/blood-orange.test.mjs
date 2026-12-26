import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { applyThemeToDocument, buildThemeForPreset, getPreset, resolveEffectiveTokens } from '../src/palette.ts'

const stylesheet = file => readFileSync(new URL('../src/' + file, import.meta.url), 'utf8')
const defaultAccentScope = ':root:is(:not([data-theme]), [data-theme="ember"]):not([data-custom-accent])'

test('the default Ember palette and pre-bootstrap CSS use the Blood Orange accent', () => {
  const ember = buildThemeForPreset('ember')
  assert.deepEqual(ember, { preset: 'ember', colors: {} })
  assert.equal(resolveEffectiveTokens(ember).accent, '#ff5026')
  assert.equal(getPreset('ember').tokens['accent-fg'], '#140900')
  const theme = stylesheet('theme.css')
  const baseRule = theme.split(':root[data-theme="ember"] {')[1].split('}')[0]
  assert.match(baseRule, /--accent: #ff5026;/i)
  const rule = theme.split(defaultAccentScope + ' {')[1].split('}')[0]
  assert.match(rule, /--accent-gradient: linear-gradient\(180deg,\s*#ff6940\s+0%,\s*#f94319\s+100%\);/i)
  assert.match(rule, /--accent-hover: #ff7048;/i)
  assert.match(rule, /--accent-pressed: #d93612;/i)
  assert.match(stylesheet('redesign.css'), /--slab: var\(--accent-gradient\);/)
})

test('switching custom accents or presets never leaves a previous Ember accent style behind', () => {
  const inline = new Map()
  const root = {
    dataset: {},
    style: {
      setProperty: (key, value) => inline.set(key, value),
      removeProperty: key => inline.delete(key),
    },
  }
  const previous = globalThis.document
  globalThis.document = { documentElement: root }
  try {
    const custom = { preset: 'ember', colors: { accent: '#F97316', surface: '#123456' } }
    const state = structuredClone(custom)
    applyThemeToDocument(custom)
    assert.equal(root.dataset.theme, 'ember')
    assert.ok(Object.hasOwn(root.dataset, 'customAccent'))
    assert.equal(inline.get('--accent'), '#f97316')
    assert.equal(inline.get('--surface'), '#123456')
    assert.deepEqual(custom, state)

    // A custom surface alone keeps Ember's default accent treatment.
    applyThemeToDocument({ preset: 'ember', colors: { surface: '#123456', accent: 'invalid' } })
    assert.equal(Object.hasOwn(root.dataset, 'customAccent'), false)
    assert.equal(inline.has('--accent'), false)
    assert.equal(inline.get('--surface'), '#123456')

    applyThemeToDocument({ preset: 'vice', colors: { accent: '#abcdef' } })
    assert.equal(root.dataset.theme, 'vice')
    assert.equal(inline.get('--accent'), '#abcdef')
    applyThemeToDocument(buildThemeForPreset('paper'))
    assert.equal(root.dataset.theme, 'paper')
    assert.equal(Object.hasOwn(root.dataset, 'customAccent'), false)
    assert.equal(inline.has('--accent'), false)
    assert.equal(inline.has('--surface'), false)

    applyThemeToDocument(buildThemeForPreset('ember'))
    assert.equal(root.dataset.theme, 'ember')
    assert.equal(Object.hasOwn(root.dataset, 'customAccent'), false)
    assert.equal(inline.size, 0)
  } finally {
    if (previous === undefined) delete globalThis.document
    else globalThis.document = previous
  }
})

test('Blood Orange interaction rules are scoped, enabled-only, and retain neutral defaults', () => {
  const css = stylesheet('redesign.css')
  const scope = ':where(' + defaultAccentScope + ')'
  assert.ok(css.includes(scope + ' .btn.primary:not(.is-running):hover:enabled'))
  assert.ok(css.includes(scope + ' .btn.primary:not(.is-running):active:enabled'))
  assert.ok(css.includes(scope + ' #topbar-launch:not(.is-running):active:enabled'))
  assert.ok(css.includes(scope + ' .switch input:checked:active:enabled + .switch-track'))
  assert.ok(css.includes(scope + ' .slider-input:active:enabled'))
  assert.match(css, /background: var\(--accent-hover\);/)
  assert.match(css, /background: var\(--accent-pressed\);/)
  assert.match(css, /box-shadow: inset 0 0 0 2px var\(--accent-pressed\);/)
  assert.match(css, /var\(--slider-accent, var\(--accent\)\) var\(--fill\)/)
  assert.match(stylesheet('vram-fit.css'), /\.fit-meter:is\(\.tight, \.over\) \{ --fit: var\(--warn\); \}/)
})
