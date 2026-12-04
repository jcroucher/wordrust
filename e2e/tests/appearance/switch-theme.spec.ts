// DoD 1.5 (E06-10): switch between two themes with no restart. Also the
// theme engine's browser-side checks: the island script runs and an injected
// inline script is blocked by the CSP (E06-08), and axe finds no serious
// issues on the fixture routes under either theme (E06-09).
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const doc = (text: string) => ({ type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text }] }] })

let api: APIRequestContext
let postPath = ''

test.beforeAll(async () => {
  api = await adminApi()
  for (const [type, title] of [['core.page', 'Visit us'], ['core.article', 'Theme fixture post']] as const) {
    const res = await api.post(`/api/v1/objects/${type}`, { data: { title, status: 'published', body: doc(`${title} body.`) } })
    expect(res.ok()).toBe(true)
    if (type === 'core.article') postPath = (await res.json()).path
  }
})

test.afterAll(async () => {
  // Leave the default theme active for the other specs.
  const themes = await (await api.get('/api/v1/appearance/themes')).json()
  if (themes.active !== 'default') {
    expect((await api.post('/api/v1/auth/step-up', { data: { password } })).ok()).toBe(true)
    expect((await api.post('/api/v1/appearance/theme', { data: { theme: 'default' } })).ok()).toBe(true)
  }
  await api.dispose()
})

async function axeClean(page: Page, path: string) {
  await page.goto(path)
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${path}: ${v.id}`)).toEqual([])
}

const routes = () => ['/', postPath, '/visit-us', '/search?q=fixture', '/no-such-page']

test('the island runs and injected inline scripts are blocked', async ({ page }) => {
  const violations: string[] = []
  page.on('console', (m) => {
    if (/Content Security Policy/i.test(m.text())) violations.push(m.text())
  })
  await page.setViewportSize({ width: 375, height: 800 })
  await page.goto('/')
  // The navigation island folds the menu behind a button on small screens.
  const menu = page.getByRole('button', { name: 'Menu' })
  await expect(menu).toBeVisible()
  await expect(menu).toHaveAttribute('aria-expanded', 'false')
  await expect(page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: 'Visit us' })).toBeHidden()
  await menu.click()
  await expect(menu).toHaveAttribute('aria-expanded', 'true')
  await expect(page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: 'Visit us' })).toBeVisible()

  // An inline script injected into the page never runs.
  await page.evaluate(() => {
    const s = document.createElement('script')
    s.textContent = 'window.__injected = true'
    document.body.append(s)
  })
  expect(await page.evaluate(() => (window as unknown as { __injected?: boolean }).__injected)).toBeUndefined()
  await expect.poll(() => violations.length).toBeGreaterThan(0)
  expect(violations.join('\n')).toMatch(/inline script/i)

  for (const path of routes()) await axeClean(page, path)
})

test('switch to the second theme and back, without a restart', async ({ page, browser }) => {
  // A separate visitor (no admin session); axe needs a page from newContext().
  const visitorContext = await browser.newContext()
  const visitor = await visitorContext.newPage()
  await visitor.goto('/')
  await expect(visitor.locator('header.site-header')).not.toHaveClass(/masthead/)

  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Appearance' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Appearance' })).toBeVisible()
  await expect(page.getByRole('radio', { name: /Default/ })).toBeChecked()
  await page.getByRole('radio', { name: /Ledger/ }).check()
  await page.getByLabel('Your password').fill(password)
  await page.getByRole('button', { name: 'Switch to Ledger' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'is live' })).toBeVisible({ timeout: 30_000 })
  await expect(page.getByRole('button', { name: 'This theme is active' })).toBeDisabled()

  // The same server process now renders every route with the new theme.
  await visitor.reload()
  await expect(visitor.locator('header.site-header')).toHaveClass(/masthead/)
  await expect(visitor.locator('ol.cards')).toBeVisible()
  for (const path of routes()) await axeClean(visitor, path)

  // The switch is a release: it's in the timeline and rolls back like one.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Releases' }).click()
  await expect(page.getByText('Switch theme to Ledger').first()).toBeVisible()

  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Appearance' }).click()
  await page.getByRole('radio', { name: /Default/ }).check()
  // A new visit to the screen asks for the password again.
  await page.getByLabel('Your password').fill(password)
  await page.getByRole('button', { name: 'Switch to Default' }).click()
  await expect(page.getByRole('status').filter({ hasText: 'is live' })).toBeVisible({ timeout: 30_000 })
  await visitor.reload()
  await expect(visitor.locator('header.site-header')).not.toHaveClass(/masthead/)
  await visitorContext.close()
})
