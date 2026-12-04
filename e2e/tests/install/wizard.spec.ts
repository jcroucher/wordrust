// DoD 1.2 (E07-09): the install wizard completes on a fresh install, can't
// finish without the key backup, and refuses on populated data.
//
// The shared e2e server already has an admin (made with `cms user create`),
// so it is the "populated" case. The fresh case starts a second `cms serve`
// on an empty database and data directory.
import AxeBuilder from '@axe-core/playwright'
import { expect, test } from '@playwright/test'
import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '../../..')
const pgHost = process.env.PGHOST ?? '/tmp'
const db = `${process.env.E2E_DB ?? 'wordrust_e2e'}_wizard`

let server: ChildProcess | null = null
let work = ''
let url = ''

function freePort(): Promise<number> {
  return new Promise((ok, fail) => {
    const s = createServer()
    s.once('error', fail)
    s.listen(0, '127.0.0.1', () => {
      const { port } = s.address() as { port: number }
      s.close(() => ok(port))
    })
  })
}

test.beforeAll(async () => {
  const base = new URL(process.env.E2E_DATABASE_URL!)
  base.pathname = `/${db}`
  execFileSync('dropdb', ['-h', pgHost, '--if-exists', '--force', db])
  execFileSync('createdb', ['-h', pgHost, db])
  work = mkdtempSync(join(tmpdir(), 'wordrust-wizard-'))
  const port = await freePort()
  url = `http://127.0.0.1:${port}`
  server = spawn(join(root, 'target', 'debug', 'cms'), ['serve'], {
    cwd: root,
    env: {
      ...process.env,
      CMS_DATABASE_URL: base.toString(),
      CMS_DATA_DIR: join(work, 'data'),
      CMS_BIND: `127.0.0.1:${port}`,
      CMS_BASE_URL: url,
      CMS_UPDATE_CHECK: 'off',
      RUST_LOG: 'warn',
    },
    stdio: ['ignore', 'inherit', 'inherit'],
  })
  const deadline = Date.now() + 60_000
  for (;;) {
    if (server.exitCode !== null) throw new Error(`cms serve exited with ${server.exitCode}`)
    try {
      if ((await fetch(`${url}/readyz`)).ok) break
    } catch {
      // not yet
    }
    if (Date.now() > deadline) throw new Error('the wizard server did not start')
    await new Promise((r) => setTimeout(r, 250))
  }
})

test.afterAll(async () => {
  if (server) {
    server.kill('SIGTERM')
    await new Promise((r) => (server!.exitCode !== null ? r(null) : server!.once('exit', r)))
  }
  if (work) rmSync(work, { recursive: true, force: true })
  if (!process.env.E2E_KEEP_DB) execFileSync('dropdb', ['-h', pgHost, '--if-exists', '--force', db])
})

test('a fresh install completes in the wizard, only after the key backup', async ({ page }) => {
  // The login page sends a fresh install to the wizard.
  await page.goto(`${url}/admin/login`)
  await expect(page.getByRole('heading', { level: 1, name: 'Set up your site' })).toBeVisible()
  await expect(page).toHaveURL(/\/admin\/install$/)
  const code = readFileSync(join(work, 'data', 'secrets', 'install.token'), 'utf8').trim()

  // Site
  await page.getByLabel('Setup code').fill('WRONG-CODE-XXXX')
  await page.getByLabel('Site title').fill('Harbour Arts')
  await page.getByLabel('Time zone').fill('Australia/Sydney')
  await page.getByRole('button', { name: 'Next' }).click()
  // Admin
  await page.getByLabel('Email').fill('owner@wizard.test')
  await page.getByLabel('Name').fill('Owner')
  await page.getByLabel('Password', { exact: true }).fill('wizard passphrase e2e')
  await page.getByLabel('Password again').fill('wizard passphrase e2e')
  await page.getByRole('button', { name: 'Next' }).click()
  // Theme
  await page.getByRole('radio', { name: /Ledger/ }).check()
  await page.getByRole('button', { name: 'Next' }).click()
  // AI provider: skip
  await expect(page.getByRole('radio', { name: /Skip for now/ })).toBeChecked()
  await page.getByRole('button', { name: 'Next' }).click()
  // Key backup: the wrong setup code sends us back to the first step.
  await page.getByRole('button', { name: 'Show the master key' }).click()
  await expect(page.getByRole('heading', { name: /Step 1 of 6: Site/ })).toBeVisible()
  await expect(page.getByRole('alert')).toContainText('setup code')
  await page.getByLabel('Setup code').fill(code)
  for (let i = 0; i < 4; i++) await page.getByRole('button', { name: 'Next' }).click()
  await expect(page.getByRole('heading', { name: /Key backup/ })).toBeVisible()

  // The wizard can't finish without the key backup.
  const finish = page.getByRole('button', { name: 'Finish setup' })
  await expect(finish).toBeDisabled()
  await page.getByRole('button', { name: 'Show the master key' }).click()
  await expect(page.getByLabel('Master key', { exact: true })).toHaveValue(/^wrk1-/)
  await expect(finish).toBeDisabled()
  // Nor through the API, skipping the acknowledgement.
  const skipped = await page.request.post(`${url}/api/v1/install`, {
    data: {
      code,
      site: { title: 'X', tagline: '', timezone: 'UTC', locale: 'en' },
      admin: { email: 'sneaky@wizard.test', name: '', password: 'wizard passphrase e2e' },
      theme: null,
      ai: { provider: 'none' },
      key_backup: null,
    },
  })
  expect(skipped.status()).toBe(422)
  expect((await skipped.json()).error.code).toBe('key_backup_required')

  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])

  await page.getByLabel('I’ve saved the master key somewhere safe, away from this server').check()
  await finish.click()
  await expect(page.getByRole('status').filter({ hasText: 'you’re logged in' })).toBeVisible({ timeout: 30_000 })
  await page.getByRole('link', { name: 'Go to the dashboard' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  // The site uses the answers: its title and the chosen theme (a release).
  const home = await page.request.get(`${url}/`)
  const html = await home.text()
  expect(html).toContain('Harbour Arts')
  expect(html).toContain('site-header masthead')
  // And the wizard is closed for good.
  const info = await (await page.request.get(`${url}/api/v1/install`)).json()
  expect(info.status).toBe('installed')
})

test('the wizard refuses on populated data', async ({ page }) => {
  // The shared server's admin was created with `cms user create`.
  await page.goto('/admin/install')
  await expect(page.getByRole('heading', { level: 1, name: 'The install wizard can’t run here' })).toBeVisible()
  await expect(page.getByRole('alert')).toContainText('already has data')
  await expect(page.getByRole('alert')).toContainText('never writes over existing data')
  const res = await page.request.post('/api/v1/install/key', { data: { code: 'anything' } })
  expect(res.status()).toBe(409)
  // The login page stays the login page.
  await page.goto('/admin/login')
  await expect(page.getByRole('heading', { level: 1, name: 'Log in' })).toBeVisible()
})
