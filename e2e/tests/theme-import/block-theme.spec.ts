// DoD 7.1 (E16b-07): Twenty Twenty-Five, converted, is a working wordrust
// theme: switched to through a release, every route renders with no serious
// axe issues. Also E16b-06/11: the Appearance screen uploads a theme .zip
// as a change request. (The e2e server runs without a builder, so the
// conversion itself is `cms theme convert` here; the builder's import is
// crates/builder/tests/theme_import.rs.)
import AxeBuilder from '@axe-core/playwright'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const root = resolve(import.meta.dirname, '../../..')
const fixture = join(root, 'fixtures/themes/twentytwentyfive')
const doc = (text: string) => ({ type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text }] }] })

let api: APIRequestContext
let postPath = ''

test.beforeAll(async () => {
  // Convert into the site repo's themes, where Appearance looks.
  const themes = join(process.env.E2E_DATA_DIR!, 'site', 'themes')
  mkdirSync(themes, { recursive: true })
  // A retried worker runs this again: convert once.
  if (!existsSync(join(themes, 'twenty-twenty-five'))) {
    execFileSync(process.env.E2E_CMS_BIN!, ['theme', 'convert', fixture, '--out', join(themes, 'twenty-twenty-five')], {
      cwd: root,
      env: { ...process.env, CMS_DATA_DIR: process.env.E2E_DATA_DIR, CMS_DATABASE_URL: process.env.E2E_DATABASE_URL },
      stdio: 'inherit',
    })
  }
  api = await adminApi()
  const cat = await (await api.post('/api/v1/terms/core.category', { data: { name: 'Converted', description: 'Posts for the converted theme.' } })).json()
  const res = await api.post('/api/v1/objects/core.article', { data: { title: 'Converted theme post', status: 'published', body: doc('Rendered by a converted theme.'), categories: [cat.id] } })
  expect(res.ok()).toBe(true)
  postPath = (await res.json()).path
  expect((await api.post('/api/v1/objects/core.page', { data: { title: 'Converted page', status: 'published', body: doc('A page.') } })).ok()).toBe(true)
})

test.afterAll(async () => {
  if (!api) return
  const themes = await (await api.get('/api/v1/appearance/themes')).json()
  if (themes.active !== 'default') {
    expect((await api.post('/api/v1/auth/step-up', { data: { password } })).ok()).toBe(true)
    expect((await api.post('/api/v1/appearance/theme', { data: { theme: 'default' } })).ok()).toBe(true)
  }
  await api.dispose()
})

async function seriousAxe(page: Page, path: string) {
  await page.goto(path)
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  return violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${path}: ${v.id} ${v.nodes.map((n) => n.target.join(' ')).join(', ')}`)
}

test('the converted Twenty Twenty-Five serves every route accessibly', async ({ page, browser }) => {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Appearance' }).click()
  await page.getByRole('radio', { name: /Twenty Twenty-Five/ }).check()
  await page.getByLabel('Your password').fill(password)
  await page.getByRole('button', { name: 'Switch to Twenty Twenty-Five' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'is live' })).toBeVisible({ timeout: 30_000 })

  const visitor = await (await browser.newContext()).newPage()
  await visitor.goto('/')
  await expect(visitor.locator('header.wp-header')).toBeVisible()
  await expect(visitor.locator('footer.wp-footer')).toContainText('Designed with')
  const problems: string[] = []
  for (const path of ['/', postPath, '/converted-page', '/category/converted', '/search?q=converted', '/no-such-page']) {
    problems.push(...(await seriousAxe(visitor, path)))
  }
  expect(problems).toEqual([])
  // The fonts come from the site itself.
  const fonts = await visitor.evaluate(() => performance.getEntriesByType('resource').map((r) => r.name).filter((n) => /\.woff2?$/.test(n)))
  const origin = new URL(visitor.url()).origin
  expect(fonts.every((f) => f.startsWith(origin))).toBe(true)
})

test('Appearance uploads a theme .zip as a change request', async ({ page }) => {
  const dir = mkdtempSync(join(tmpdir(), 'tt5-zip-'))
  const zip = join(dir, 'twentytwentyfive.zip')
  execFileSync('zip', ['-qr', zip, 'twentytwentyfive'], { cwd: join(root, 'fixtures/themes') })
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Appearance' }).click()
  await page.getByLabel('Theme .zip').setInputFiles(zip)
  await page.getByRole('button', { name: 'Import theme' }).click()
  await page.getByRole('link', { name: 'its change request' }).click()
  await expect(page.getByRole('heading', { name: 'Import the WordPress theme twentytwentyfive.zip' })).toBeVisible()
})
