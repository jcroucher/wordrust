// The final demonstration's step 15 (docs/definition-of-done.md, "Final"):
// with the AI offline (its provider's host blocked, as the builder reports
// it), the operations suite succeeds: publish and schedule a post, upload
// media, edit a record of a schema-defined type, submit a form, place an
// order, release a theme token change from the visual editor, roll that
// release back, and run `cms export`.
//
// The demo's own custom type comes from its CPT UI and ACF schemas, which
// the builder applies; this server runs without one, so the record edited
// is a product (commerce.product), the platform's schema-defined type.
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync, statSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { expect, test, type APIResponse, type Page } from '@playwright/test'
import { adminApi, waitForEmail } from '../helpers/mailbox'
import { setUpStore } from '../commerce/store'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const root = resolve(import.meta.dirname, '../../..')
// A 1×1 PNG.
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64')

function psql(sql: string): string {
  return execFileSync('psql', [process.env.E2E_DATABASE_URL!, '-Atc', sql], { encoding: 'utf8' }).trim()
}

test.beforeAll(() => {
  const json = JSON.stringify({
    at: new Date(Date.now() + 3_600_000).toISOString(),
    provider: 'anthropic',
    model: 'claude-opus-5-5',
    error: 'transport: connection refused',
    error_at: new Date().toISOString(),
  })
  psql(`INSERT INTO settings (key, value) VALUES ('agent.status', '${json}'::jsonb)
        ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()`)
})

test.afterAll(() => {
  psql(`DELETE FROM settings WHERE key = 'agent.status'`)
})

async function ok(p: Promise<APIResponse>, status?: number) {
  const r = await p
  if (status) expect(r.status(), await r.text()).toBe(status)
  else expect(r.ok(), `${r.status()} ${await r.text()}`).toBe(true)
  return r.json()
}

async function login(page: Page) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
}

async function stylesheet(request: Page['request']): Promise<string> {
  const home = await (await request.get('/')).text()
  const href = /<link rel="stylesheet" href="([^"]+)"/.exec(home)![1]!
  return (await request.get(href)).text()
}

test('the operations suite runs with the AI offline', async ({ page, browser, request }) => {
  test.setTimeout(240_000)
  const started = new Date().toISOString()
  const stamp = Date.now().toString(36)
  const api = await adminApi()
  expect((await ok(api.get('/api/v1/agent/status'))).reason).toBe('provider_failed')

  // 1. Publish a post, and schedule one.
  const post = await ok(api.post('/api/v1/objects/core.article', { data: { title: `Offline ${stamp}`, status: 'published' } }), 201)
  expect((await request.get(post.path)).status()).toBe(200)
  const later = await ok(
    api.post('/api/v1/objects/core.article', { data: { title: `Later ${stamp}`, status: 'scheduled', published_at: new Date(Date.now() + 5_000).toISOString() } }),
    201,
  )
  expect((await request.get(later.path)).status()).toBe(404)

  // 2. Upload media through the library.
  await login(page)
  const nav = page.getByRole('navigation', { name: 'Admin' })
  await nav.getByRole('link', { name: 'Media' }).click()
  await page.getByLabel('Upload files').setInputFiles({ name: `offline-${stamp}.png`, mimeType: 'image/png', buffer: png })
  await expect(page.locator('.media-grid button', { hasText: `offline-${stamp}.png` })).toBeVisible()

  // 3. Edit a record of a schema-defined type.
  const { productPath } = await setUpStore()
  const product = (await ok(api.get('/api/v1/objects/commerce.product?q=E2E%20tee'))).items.find((p: { title: string }) => p.title === 'E2E tee')
  const full = await ok(api.get(`/api/v1/objects/commerce.product/${product.id}`))
  await ok(api.patch(`/api/v1/objects/commerce.product/${product.id}`, { data: { version: full.version, excerpt: `Edited offline ${stamp}` } }))
  expect(await (await request.get(productPath)).text()).toContain(`Edited offline ${stamp}`)

  // 4. A form on a page, submitted by a visitor (after the spam traps' delay).
  const form = await ok(
    api.post('/api/v1/forms', {
      data: {
        slug: `offline-${stamp}`,
        title: 'Contact (offline)',
        fields: [
          { name: 'your_name', type: 'text', label: 'Your name', required: true },
          { name: 'your_email', type: 'email', label: 'Your email', required: true },
        ],
        mail: [{ to: 'office@e2e.test', subject: 'Offline: {{ fields.your_name }}', body: 'From {{ fields.your_email }}' }],
      },
    }),
    201,
  )
  const contact = await ok(
    api.post('/api/v1/objects/core.page', {
      data: { title: `Contact ${stamp}`, status: 'published', sections: [{ id: 'f', type: 'form', settings: { form: form.slug } }] },
    }),
    201,
  )
  const visitor = await browser.newContext()
  const vpage = await visitor.newPage()
  await vpage.goto(contact.path)
  await vpage.getByLabel('Your name').fill('Olive Offline')
  await vpage.getByLabel('Your email').fill('olive@e2e.test')
  await vpage.waitForTimeout(3_200)
  await vpage.locator('form.form').getByRole('button').click()
  await expect(vpage.locator('.form__note--sent')).toBeVisible()
  const mail = await waitForEmail(api, 'office@e2e.test', 'core.form-mail', started)
  expect(mail.subject).toBe('Offline: Olive Offline')

  // 5. Place an order and pay (on the Stripe stand-in).
  await vpage.goto(productPath)
  await vpage.getByRole('radio', { name: /^S – 25\.00 AUD/ }).check()
  await vpage.getByRole('button', { name: 'Add to cart' }).click()
  await vpage.getByLabel(/^Country/).fill('AU')
  await vpage.getByLabel('State').fill('QLD')
  await vpage.getByLabel('Postcode').fill('4000')
  await vpage.getByRole('button', { name: 'See shipping' }).click()
  await vpage.getByRole('radio', { name: /Flat rate – 10\.00 AUD/ }).check()
  await vpage.getByRole('button', { name: 'Choose' }).click()
  await vpage.getByRole('link', { name: 'Check out' }).click()
  await vpage.getByLabel(/^Email/).fill('olive@e2e.test')
  await vpage.getByLabel(/^Full name/).fill('Olive Offline')
  await vpage.getByLabel(/^Address/).fill('2 Harbour St')
  await vpage.getByLabel(/^City or suburb/).fill('Brisbane')
  await vpage.getByRole('button', { name: 'Pay' }).click()
  await expect(vpage).toHaveURL(new RegExp(`^${process.env.E2E_STRIPE}/pay/`))
  await vpage.getByRole('button', { name: 'Pay' }).click()
  await expect(vpage.getByRole('status')).toContainText('your order is paid')
  await waitForEmail(api, 'olive@e2e.test', 'commerce.order-confirmation', started)
  await visitor.close()

  // 6. A token change from the visual editor, released.
  const accent = '#5b2a86'
  expect(await stylesheet(request)).not.toContain(accent)
  const before = (await ok(api.get('/api/v1/releases'))).active_id
  await nav.getByRole('link', { name: 'Design' }).click()
  await page.getByRole('button', { name: /Tokens/ }).click()
  await page.locator('#token-color-light-accent').fill(accent)
  await page.locator('#token-color-light-accent').press('Enter')
  await expect(page.locator('.design__status')).toHaveText(/Draft saved/)
  await page.getByRole('button', { name: 'Publish…' }).click()
  const dialog = page.getByRole('region', { name: 'Publish these changes' })
  await dialog.getByLabel('Your password').fill(password)
  await dialog.getByRole('button', { name: 'Publish', exact: true }).click()
  await expect(page.getByRole('status').filter({ hasText: 'Published as release' })).toBeVisible({ timeout: 30_000 })
  const released = (await ok(api.get('/api/v1/releases'))).active_id
  expect(released).not.toBe(before)
  expect(await stylesheet(request)).toContain(accent)

  // 7. …and rolled back.
  await ok(api.post('/api/v1/auth/step-up', { data: { password } }))
  const back = await ok(api.post(`/api/v1/releases/${released}/rollback`, { data: { reason: 'final demo: roll back the token change' } }))
  expect(back.active_id).toBe(before)
  expect(await stylesheet(request)).not.toContain(accent)

  // The scheduled post went live meanwhile (the scheduler runs every minute).
  await expect
    .poll(async () => (await ok(api.get(`/api/v1/objects/core.article/${later.id}`))).status, { timeout: 75_000, intervals: [2_000] })
    .toBe('published')

  // 8. `cms export`, with the real binary.
  const work = mkdtempSync(join(tmpdir(), 'wordrust-e2e-offline-'))
  const bundle = join(work, 'site.zip')
  execFileSync(process.env.E2E_CMS_BIN!, ['export', '--out', bundle], {
    env: { ...process.env, CMS_DATABASE_URL: process.env.E2E_DATABASE_URL!, CMS_DATA_DIR: process.env.E2E_DATA_DIR!, RUST_LOG: 'warn' },
    cwd: root,
    stdio: 'inherit',
  })
  expect(statSync(bundle).size).toBeGreaterThan(0)
  rmSync(work, { recursive: true, force: true })

  // Still offline throughout.
  expect((await ok(api.get('/api/v1/agent/status'))).online).toBe(false)
  await api.dispose()
})
