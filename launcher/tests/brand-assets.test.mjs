import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { inflateSync } from 'node:zlib'

const file = path => readFileSync(new URL('../' + path, import.meta.url))
const text = path => file(path).toString('utf8')
const primary = '#FF5026'

test('standalone brand marks use the Blood Orange identity', () => {
  for (const name of ['Dawn.svg', 'Dawn-static.svg', 'H5.svg', 'H5-static.svg', 'H5-mini.svg']) {
    const source = text('public/brand/' + name)
    assert.ok(source.includes(`fill="${primary}"`), name)
    assert.doesNotMatch(source, /#ff7412/i, name)
    assert.match(source, /aria-label="Vodka Rebirth"/, name)
  }
  assert.match(text('public/brand/H5-mini.svg'), /fill="#141210"/)
})

test('inline brand marks retain the live accent and use the new fallback', () => {
  for (const path of ['index.html', 'src/controls.ts', 'src/shell.ts']) {
    assert.ok(text(path).includes(`fill="var(--accent, ${primary})"`), path)
  }
})

test('benchmark report retains the current theme accent with the Blood Orange fallback', () => {
  assert.ok(text('src/pages/benchmark/report.ts').includes(`accent: token('--accent', '${primary}')`))
})

// Decode only the icons' existing PNG format: non-interlaced, 8-bit RGBA.
// Inspect actual pixels, not compressed byte strings or size alone.
function rgba(png) {
  assert.deepEqual(png.subarray(0, 8), Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]))
  const width = png.readUInt32BE(16), height = png.readUInt32BE(20)
  assert.deepEqual([...png.subarray(24, 29)], [8, 6, 0, 0, 0])
  const idat = []
  for (let offset = 8; offset < png.length;) {
    const size = png.readUInt32BE(offset)
    if (png.toString('ascii', offset + 4, offset + 8) === 'IDAT') idat.push(png.subarray(offset + 8, offset + 8 + size))
    offset += size + 12
  }
  const data = inflateSync(Buffer.concat(idat)), stride = width * 4
  assert.equal(data.length, (stride + 1) * height)
  const pixels = Buffer.alloc(stride * height)
  for (let y = 0; y < height; y++) {
    const filter = data[y * (stride + 1)]
    assert.ok(filter <= 4)
    for (let x = 0; x < stride; x++) {
      const i = y * stride + x
      const a = x >= 4 ? pixels[i - 4] : 0, b = y ? pixels[i - stride] : 0
      const c = y && x >= 4 ? pixels[i - stride - 4] : 0
      const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c)
      const paeth = pa <= pb && pa <= pc ? a : pb <= pc ? b : c
      const predictor = [0, a, b, Math.floor((a + b) / 2), paeth][filter]
      pixels[i] = (data[y * (stride + 1) + x + 1] + predictor) & 255
    }
  }
  return { width, height, pixels }
}

test('taskbar icon retains all seven transparent two-tone image sizes in the new identity', () => {
  const ico = file('src-tauri/icons/icon.ico'), png = file('src-tauri/icons/icon.png')
  const sizes = [16, 24, 32, 48, 64, 128, 256]
  assert.equal(ico.readUInt32LE(0), 0x00010000)
  assert.equal(ico.readUInt16LE(4), sizes.length)
  for (const [index, expected] of sizes.entries()) {
    const entry = 6 + index * 16
    assert.equal(ico[entry] || 256, expected)
    assert.equal(ico[entry + 1] || 256, expected)
    assert.equal(ico.readUInt16LE(entry + 6), 32)
    const offset = ico.readUInt32LE(entry + 12), length = ico.readUInt32LE(entry + 8)
    const image = ico.subarray(offset, offset + length)
    assert.equal(image.length, length)
    if (expected === 256) assert.deepEqual(image, png)
    const { width, height, pixels } = rgba(image)
    assert.equal(width, expected)
    assert.equal(height, expected)
    let accent = 0, dark = 0, transparent = 0, legacy = 0
    for (let i = 0; i < pixels.length; i += 4) {
      const color = pixels.readUInt32BE(i)
      if (color === 0xff5026ff) accent++
      if (color === 0x141210ff) dark++
      if (color === 0xff7412ff) legacy++
      if (pixels[i + 3] === 0) transparent++
    }
    assert.ok(accent > 0, `${expected}px primary accent`)
    assert.ok(dark > 0, `${expected}px dark cutout`)
    assert.ok(transparent > 0, `${expected}px transparent corners`)
    assert.equal(legacy, 0, `${expected}px legacy accent`)
  }
})
