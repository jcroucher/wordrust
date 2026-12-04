// Admin smoke test against a real server: login → create page → edit in Tiptap → publish →
// view → upload media → featured image → trash. Needs CMS_URL, CMS_ADMIN_EMAIL, CMS_ADMIN_PASSWORD.
import { crc32, deflateSync } from 'node:zlib'
import { expect, test } from '@playwright/test'

const email = process.env.CMS_ADMIN_EMAIL ?? 'admin@example.com'
const password = process.env.CMS_ADMIN_PASSWORD ?? ''

/** A tiny red PNG with a unique text chunk, so uploads never dedupe against earlier runs. */
function uniquePng(tag: string): Buffer {
  const chunk = (type: string, data: Buffer) => {
    const td = Buffer.concat([Buffer.from(type, 'latin1'), data])
    const len = Buffer.alloc(4)
    len.writeUInt32BE(data.length)
    const crc = Buffer.alloc(4)
    crc.writeUInt32BE(crc32(td) >>> 0)
    return Buffer.concat([len, td, crc])
  }
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(2, 0)
  ihdr.writeUInt32BE(2, 4)
  ihdr.set([8, 2, 0, 0, 0], 8)
  const raw = Buffer.from([0, 255, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255, 0, 0])
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('tEXt', Buffer.from(`Comment\0${tag}`, 'latin1')),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0)),
  ])
}

test('edit a page end to end', async ({ page, request }) => {
  test.skip(!password, 'set CMS_ADMIN_PASSWORD')
  const consoleErrors: string[] = []
  // The first GET /auth/me is expected to 401 before login; the browser logs that as an error.
  page.on('console', (m) => m.type() === 'error' && !m.text().includes('status of 401') && consoleErrors.push(m.text()))
  const stamp = Date.now().toString(36)
  const title = `Contact ${stamp}`

  // Log in.
  await page.goto('/admin/')
  await expect(page).toHaveURL(/\/admin\/login/)
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
  // Taxonomies are not content screens.
  await expect(page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Categories' })).toHaveCount(0)

  // Create a page with a heading and a paragraph.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Pages' }).click()
  await page.getByRole('link', { name: 'Add Page' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Add page' })).toBeVisible()
  await page.getByLabel('Title', { exact: true }).fill(title)
  const body = page.locator('.tiptap')
  await body.click()
  await page.keyboard.type('Get in touch')
  await page.getByRole('button', { name: 'Heading 2' }).click()
  await page.keyboard.press('End')
  await page.keyboard.press('Enter')
  await page.keyboard.type('We reply within a day.')
  await page.getByRole('button', { name: 'Save draft' }).click()
  await expect(page.locator('#main .alert--success', { hasText: 'Saved.' })).toBeVisible()
  await expect(page).toHaveURL(/\/admin\/content\/core\.page\/[0-9a-f-]{36}$/)

  // Edit the body again and publish.
  await body.click()
  await page.keyboard.press('ControlOrMeta+End')
  await page.keyboard.type(' Usually sooner.')
  await page.getByRole('button', { name: 'Publish' }).click()
  await expect(page.locator('#main .alert--success', { hasText: 'Published.' })).toBeVisible()

  // The public page answers 200 with the title.
  const view = page.getByRole('link', { name: /View/ })
  const href = await view.getAttribute('href')
  expect(href).toBeTruthy()
  const pub = await request.get(href!)
  expect(pub.status()).toBe(200)
  expect(await pub.text()).toContain(title)

  // Upload an image in the media library and give it alt text.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Media' }).click()
  await page.getByLabel('Upload files').setInputFiles({ name: `red-${stamp}.png`, mimeType: 'image/png', buffer: uniquePng(stamp) })
  const tile = page.getByRole('button', { name: new RegExp(`red-${stamp}\\.png`) })
  await expect(tile).toBeVisible()
  await tile.click()
  await page.getByLabel('Alt text').fill('A red square')
  await page.getByRole('button', { name: 'Save details' }).click()

  // Back to the page: set the featured image and save.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Pages' }).click()
  await page.getByRole('link', { name: title, exact: true }).click()
  await expect(page.getByLabel('Title', { exact: true })).toHaveValue(title)
  await expect(page.locator('.tiptap')).toContainText('Usually sooner.')
  await page.getByRole('button', { name: 'Choose image' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: new RegExp(`red-${stamp}\\.png`) }).click()
  await dialog.getByRole('button', { name: 'Select' }).click()
  await expect(page.getByRole('complementary', { name: 'Publishing and settings' }).getByRole('img', { name: 'A red square' })).toBeVisible()
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.locator('#main .alert--success', { hasText: 'Saved.' })).toBeVisible()

  // Reload: the featured image preview comes from GET /media/{id}.
  await page.reload()
  await expect(page.getByRole('complementary', { name: 'Publishing and settings' }).getByRole('img', { name: 'A red square' })).toBeVisible()

  // Unsaved changes prompt before leaving.
  await page.getByLabel('Title', { exact: true }).fill(`${title} (edited)`)
  page.once('dialog', (d) => d.dismiss())
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Pages' }).click()
  await expect(page.getByLabel('Title', { exact: true })).toHaveValue(`${title} (edited)`)
  await page.getByLabel('Title', { exact: true }).fill(title)
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.locator('#main .alert--success', { hasText: 'Saved.' })).toBeVisible()

  // Trash it: gone from the default list, present under Trash, public URL 404.
  await page.getByRole('button', { name: 'Move to trash' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Pages' })).toBeVisible()
  await expect(page.getByRole('link', { name: title, exact: true })).toHaveCount(0)
  await page.getByLabel('Status', { exact: true }).selectOption('trash')
  await expect(page.getByRole('link', { name: title, exact: true })).toBeVisible()
  expect((await request.get(href!)).status()).toBe(404)

  expect(consoleErrors).toEqual([])
})
