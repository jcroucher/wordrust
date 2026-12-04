// DoD M1 1.4 (docs/definition-of-done.md): upload media with alt text; variants
// and srcset render. Uploads a generated image through the admin, fixes the
// missing-alt warning, uses it as a post's featured image, and checks the public
// page's <picture>/srcset and that every candidate URL serves an image.
import { deflateSync } from 'node:zlib'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

/** A `w`×`h` RGB PNG with a gradient, built by hand (no fixture file). */
function png(w: number, h: number): Buffer {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
    return c >>> 0
  })
  const crc = (buf: Buffer) => {
    let c = 0xffffffff
    for (const b of buf) c = crcTable[(c ^ b) & 0xff]! ^ (c >>> 8)
    return (c ^ 0xffffffff) >>> 0
  }
  const chunk = (type: string, data: Buffer) => {
    const len = Buffer.alloc(4)
    len.writeUInt32BE(data.length)
    const body = Buffer.concat([Buffer.from(type, 'ascii'), data])
    const sum = Buffer.alloc(4)
    sum.writeUInt32BE(crc(body))
    return Buffer.concat([len, body, sum])
  }
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(w, 0)
  ihdr.writeUInt32BE(h, 4)
  ihdr[8] = 8 // bit depth
  ihdr[9] = 2 // RGB
  const raw = Buffer.alloc((w * 3 + 1) * h)
  for (let y = 0; y < h; y++) {
    const row = y * (w * 3 + 1)
    for (let x = 0; x < w; x++) {
      raw[row + 1 + x * 3] = (x * 255) / w
      raw[row + 2 + x * 3] = (y * 255) / h
      raw[row + 3 + x * 3] = 160
    }
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0)),
  ])
}

async function seriousAxeViolations(page: Page) {
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  return violations
    .filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .map((v) => `${v.id}: ${v.help} (${v.nodes.map((n) => n.target.join(' ')).join(', ')})`)
}

test('upload media with alt text; variants and srcset render', async ({ page, request }) => {
  await page.goto('/admin/')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  // 1. Upload through the library.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Media' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Media' })).toBeVisible()
  await page.getByLabel('Upload files').setInputFiles({ name: 'harbour.png', mimeType: 'image/png', buffer: png(1000, 600) })
  const tile = page.locator('.media-grid button', { hasText: 'harbour.png' })
  await expect(tile).toBeVisible()
  await expect(tile.getByText('No alt text')).toBeVisible()

  // 2. The missing alt is flagged until it is written.
  await tile.click()
  const details = page.getByRole('complementary', { name: 'Media details' })
  await expect(details.getByText('This image has no alt text.')).toBeVisible()
  expect(await seriousAxeViolations(page)).toEqual([])
  await details.getByLabel('Alt text').fill('A harbour in the evening light')
  await details.getByLabel('Across (%)').fill('30')
  await details.getByLabel('Down (%)').fill('40')
  await details.getByRole('button', { name: 'Save details' }).click()
  await expect(details.getByText('This image has no alt text.')).toBeHidden()
  await expect(tile.getByText('No alt text')).toBeHidden()

  // 3. Use it as a featured image (over the API, with the session's CSRF token).
  const me = await page.request.get('/api/v1/auth/me')
  const csrf = (await me.json()).csrf_token as string
  const list = await (await page.request.get('/api/v1/media')).json()
  const media = list.items.find((m: { filename: string }) => m.filename === 'harbour.png')
  expect(media.alt).toBe('A harbour in the evening light')
  expect(media.focal).toEqual({ x: 0.3, y: 0.4 })
  const created = await page.request.post('/api/v1/objects/core.article', {
    headers: { 'x-csrf-token': csrf },
    data: { title: 'Evening harbour', status: 'published', published_at: '2026-10-01T18:00:00Z', featured_image: media.id },
  })
  expect(created.status()).toBe(201)
  const post = await created.json()

  // 4. The public page has a <picture> with WebP sources and a srcset.
  const pub = await page.context().newPage()
  const res = await pub.goto(post.path)
  expect(res?.status()).toBe(200)
  const picture = pub.locator('figure.featured picture')
  await expect(picture).toHaveCount(1)
  await expect(picture.locator('source[type="image/webp"]')).toHaveCount(1)
  const img = picture.getByRole('img', { name: 'A harbour in the evening light' })
  await expect(img).toBeVisible()
  const srcset = (await img.getAttribute('srcset'))!
  expect(srcset).toContain(`/media/${media.sha256}/v/640.png 640w`)
  expect(srcset).toContain(' 1000w')
  expect(await img.getAttribute('sizes')).toBeTruthy()
  expect(await img.getAttribute('width')).toBe('1000')
  // The focal point is a class pair (no inline style under the strict CSP).
  expect(await img.getAttribute('style')).toBeNull()
  const cls = (await img.getAttribute('class')) ?? ''
  expect(cls).toContain('fx-30')
  expect(cls).toContain('fy-40')
  expect(await img.evaluate((el) => getComputedStyle(el).objectPosition)).toBe('30% 40%')
  await expect.poll(() => img.evaluate((el: HTMLImageElement) => el.complete && el.naturalWidth > 0)).toBe(true)
  // The browser picked a candidate from the srcset.
  expect(await img.evaluate((el: HTMLImageElement) => el.currentSrc)).toContain(`/media/${media.sha256}/`)

  // Every candidate (both formats) serves an image, cached as immutable.
  const webpSet = (await picture.locator('source[type="image/webp"]').getAttribute('srcset'))!
  const urls = [srcset, webpSet].flatMap((s) => s.split(', ').map((c) => c.split(' ')[0]!))
  expect(urls.length).toBeGreaterThanOrEqual(8)
  for (const u of urls) {
    const r = await request.get(new URL(u, pub.url()).href)
    expect(r.status(), u).toBe(200)
    expect(r.headers()['content-type'], u).toMatch(/^image\/(png|webp)$/)
    expect(r.headers()['cache-control'], u).toContain('immutable')
  }
  // Off the allow-list: no arbitrary resizing.
  const bad = await request.get(new URL(`/media/${media.sha256}/v/641.webp`, pub.url()).href)
  expect(bad.status()).toBe(404)

  expect(await seriousAxeViolations(pub)).toEqual([])
})
