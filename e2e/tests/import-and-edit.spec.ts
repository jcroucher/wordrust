// The content-slice DoD (docs/slices/content-slice.md "Done when"): import a real
// WordPress export through the admin, open an old WordPress URL on the public site,
// edit that page in the Tiptap editor, see the edit live, and re-run the import
// without duplicating or clobbering anything.
import { readFileSync } from 'node:fs'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const wxr = process.env.E2E_WXR!
const uploadsZip = process.env.E2E_UPLOADS_ZIP!

/** The path of the fixture item titled `title`, taken from its WordPress <link>. */
function oldPath(title: string): string {
  const xml = readFileSync(wxr, 'utf8')
  for (const item of xml.split('<item>').slice(1)) {
    if (item.includes(`<title><![CDATA[${title}]]></title>`)) {
      const link = /<link>(.*?)<\/link>/.exec(item)?.[1]
      if (link) return new URL(link).pathname
    }
  }
  throw new Error(`no fixture item titled ${title}`)
}

async function seriousAxeViolations(page: Page) {
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  return violations
    .filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .map((v) => `${v.id}: ${v.help} (${v.nodes.map((n) => n.target.join(' ')).join(', ')})`)
}

async function runImport(page: Page, opts: { overwrite: boolean }) {
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: /Import/ }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Import from WordPress' })).toBeVisible()
  await page.getByLabel('WordPress export file (.xml)').setInputFiles(wxr)
  await page.getByLabel('Uploads folder as a .zip (optional)').setInputFiles(uploadsZip)
  await page.getByLabel('Overwrite items edited since the last import').setChecked(opts.overwrite)
  await page.getByRole('button', { name: 'Run import' }).click()
  await expect(page.locator('#main').getByText('Import finished.')).toBeVisible({ timeout: 90_000 })
}

/** The number shown for `key` in the import summary. */
async function count(page: Page, key: string): Promise<number> {
  const row = page.locator('dl.counts > div').filter({ has: page.getByRole('term').filter({ hasText: new RegExp(`^${key.replace(/_/g, ' ')}$`) }) })
  if ((await row.count()) === 0) return 0
  return Number(await row.getByRole('definition').innerText())
}

async function total(page: Page, type: string): Promise<number> {
  const res = await page.request.get(`/api/v1/objects/${type}?limit=1`)
  expect(res.ok()).toBe(true)
  return (await res.json()).total
}

test('import a WordPress site, then edit one of its pages', async ({ page, request }) => {
  const consoleErrors: string[] = []
  // The first GET /auth/me 401s before login; the browser logs that as an error.
  page.on('console', (m) => m.type() === 'error' && !m.text().includes('status of 401') && consoleErrors.push(m.text()))

  // 1. Log in.
  await page.goto('/admin/')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  // 2. Import the fixture site with its uploads, and read the report.
  await runImport(page, { overwrite: false })
  expect(await count(page, 'posts')).toBe(12)
  expect(await count(page, 'pages')).toBe(8)
  expect(await count(page, 'attachments')).toBe(4)
  expect(await count(page, 'authors')).toBe(2)
  expect(await count(page, 'needs_review')).toBeGreaterThan(0)
  await expect(page.getByRole('heading', { name: /Needs review/ })).toBeVisible()
  // Unsupported content is named, e.g. the unknown plugin block and shortcode.
  await expect(page.getByText('acme/pricing-table', { exact: true }).first()).toBeVisible()
  await expect(page.getByText('contact-form-7', { exact: true }).first()).toBeVisible()
  await expect(page.getByRole('heading', { name: /Users who need a password reset \(2\)/ })).toBeVisible()
  // The fixture's permalinks match the new routes, so only old upload URLs need redirects.
  expect(await count(page, 'media_redirects')).toBeGreaterThan(0)
  const pagesAfterImport = await total(page, 'core.page')
  const postsAfterImport = await total(page, 'core.article')

  // 3. The old WordPress URL of "About Us" works on the new site.
  const aboutOld = oldPath('About Us')
  expect(aboutOld).toBe('/about/')
  const pub = await page.context().newPage()
  const res = await pub.goto(aboutOld)
  expect(res?.status()).toBe(200)
  await expect(pub).toHaveTitle('About Us | Fixture Site')
  await expect(pub.getByRole('heading', { level: 1, name: 'About Us' })).toBeVisible()
  await expect(pub.getByText('We build')).toBeVisible()
  await expect(pub.getByRole('heading', { level: 2, name: 'Our values' })).toBeVisible()
  const img = pub.getByRole('main').getByRole('img', { name: 'A harbour at dawn' }).first()
  await expect(img).toBeVisible()
  expect(await img.evaluate((el: HTMLImageElement) => el.complete && el.naturalWidth > 0)).toBe(true)
  const src = await img.getAttribute('src')
  const imgRes = await request.get(new URL(src!, pub.url()).href)
  expect(imgRes.status()).toBe(200)
  expect(imgRes.headers()['content-type']).toMatch(/^image\//)
  expect(await seriousAxeViolations(pub)).toEqual([])
  const publicUrl = pub.url()

  // 4. Edit the page in the admin: change a paragraph, add a heading, save (it stays published).
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Pages' }).click()
  await page.getByRole('link', { name: 'About Us', exact: true }).click()
  await expect(page.getByLabel('Title', { exact: true })).toHaveValue('About Us')
  const body = page.locator('.tiptap')
  await expect(body).toContainText('We build')
  await body.getByText('We build').click()
  await page.keyboard.press('End')
  await page.keyboard.type(' Edited in wordrust.')
  // Go to the end of the last list item, then leave the list with a second Enter.
  await body.getByText('Honesty').click()
  await page.keyboard.press('End')
  await page.keyboard.press('Enter')
  await page.keyboard.press('Enter')
  await page.getByRole('button', { name: 'Heading 2' }).click()
  await expect(body).toBeFocused() // the toolbar hands focus back to the editor
  await page.keyboard.type('Visit us')
  await expect(body.getByRole('heading', { level: 2, name: 'Visit us' })).toBeVisible()
  expect(await seriousAxeViolations(page)).toEqual([])
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.locator('#main .alert--success', { hasText: 'Saved.' })).toBeVisible()

  // 5. The public page shows the edit.
  await pub.reload()
  await expect(pub.getByText('Edited in wordrust.')).toBeVisible()
  await expect(pub.getByRole('heading', { level: 2, name: 'Visit us' })).toBeVisible()

  // 6. Re-running the import duplicates nothing and keeps the edit.
  await runImport(page, { overwrite: false })
  expect(await count(page, 'created')).toBe(0)
  expect(await count(page, 'kept_edited')).toBe(1)
  expect(await total(page, 'core.page')).toBe(pagesAfterImport)
  expect(await total(page, 'core.article')).toBe(postsAfterImport)
  await pub.goto(publicUrl)
  await expect(pub.getByText('Edited in wordrust.')).toBeVisible()

  // 7. With "overwrite" ticked, the WordPress version comes back.
  await runImport(page, { overwrite: true })
  expect(await count(page, 'updated')).toBe(1)
  await pub.goto(publicUrl)
  await expect(pub.getByRole('heading', { level: 2, name: 'Our values' })).toBeVisible()
  await expect(pub.getByText('Edited in wordrust.')).toHaveCount(0)

  expect(consoleErrors).toEqual([])
})
