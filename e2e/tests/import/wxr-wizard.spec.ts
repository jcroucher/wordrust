// M5 DoD 5.1 (E14-13): the migration wizard completes on the M5 fixture site
// (50 pages, 200 posts, media, accounts): Source → Inventory → Mapping → Dry
// run → Report → Cutover. The report lists every unconverted block and
// shortcode and checks every old URL; the commit imports into the live site
// as a job, after a step-up, and the live site answers the old URLs.
//
// The import changes the whole site (250 items, a static front page), so this
// spec runs its own `cms serve` on its own database and data directory.
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const root = resolve(import.meta.dirname, '../../..')
const fixture = join(root, 'fixtures', 'wp-site')
const pgHost = process.env.PGHOST ?? '/tmp'
const db = `${process.env.E2E_DB ?? 'wordrust_e2e'}_migrate`
const email = 'owner@migrate.test'
const password = 'migrate passphrase e2e'

let server: ChildProcess | null = null
let work = ''
let url = ''
let uploadsZip = ''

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
  work = mkdtempSync(join(tmpdir(), 'wordrust-migrate-'))
  uploadsZip = join(work, 'uploads.zip')
  execFileSync('zip', ['-qr', uploadsZip, '.'], { cwd: join(fixture, 'uploads') })
  const port = await freePort()
  url = `http://127.0.0.1:${port}`
  const env = {
    ...process.env,
    CMS_DATABASE_URL: base.toString(),
    CMS_DATA_DIR: join(work, 'data'),
    CMS_BIND: `127.0.0.1:${port}`,
    CMS_BASE_URL: url,
    CMS_UPDATE_CHECK: 'off',
    RUST_LOG: 'warn',
  }
  const cms = join(root, 'target', 'debug', 'cms')
  execFileSync(cms, ['migrate'], { cwd: root, env, stdio: 'inherit' })
  execFileSync(cms, ['user', 'create', '--email', email, '--name', 'Owner', '--role', 'admin', '--password', password], { cwd: root, env, stdio: 'inherit' })
  server = spawn(cms, ['serve'], { cwd: root, env, stdio: ['ignore', 'inherit', 'inherit'] })
  const deadline = Date.now() + 60_000
  for (;;) {
    if (server.exitCode !== null) throw new Error(`cms serve exited with ${server.exitCode}`)
    try {
      if ((await fetch(`${url}/readyz`)).ok) break
    } catch {
      // not yet
    }
    if (Date.now() > deadline) throw new Error('the migration server did not start')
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

async function noSeriousAxe(page: Page) {
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
}

test('the migration wizard takes the fixture site to the live site', async ({ page }) => {
  test.setTimeout(600_000)
  const main = page.locator('#main')
  await page.goto(`${url}/admin/login`)
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  // ① Source
  await page.goto(`${url}/admin/migrate`)
  await page.getByLabel('WordPress export file (.xml)').setInputFiles(join(fixture, 'site.xml'))
  await page.getByLabel('Uploads folder as a .zip (optional)').setInputFiles(uploadsZip)
  await page.getByLabel('Users with their passwords (optional)').setInputFiles(join(fixture, 'site.sql'))
  await page.getByRole('button', { name: 'Take stock' }).click()

  // ② Inventory
  await expect(page.getByRole('heading', { name: 'What the export contains' })).toBeVisible({ timeout: 60_000 })
  const counts = main.locator('dl.counts').first()
  await expect(counts).toContainText('Published posts200')
  await expect(counts).toContainText('Published pages50')
  await page.getByRole('button', { name: 'Next: mapping' }).click()

  // ③ Mapping: the defaults
  await expect(page.getByRole('heading', { name: 'Where everything goes' })).toBeVisible()
  await page.getByRole('button', { name: 'Next: dry run' }).click()

  // ④ Dry run
  await page.getByRole('button', { name: 'Start dry run' }).click()
  await expect(main.getByText('Dry run finished.')).toBeVisible({ timeout: 300_000 })
  await page.getByRole('button', { name: 'Next: report' }).click()

  // ⑤ Report: unconverted content, and every old URL against staging
  await expect(page.getByRole('heading', { level: 2, name: 'Report' })).toBeVisible()
  await expect(main.getByText('Every old URL answers here, directly or by redirect.')).toBeVisible({ timeout: 120_000 })
  const unconverted = main.locator('section', { has: page.getByRole('heading', { name: /Content that wasn't converted/ }) })
  await expect(unconverted).toContainText('acme/pricing-table')
  await expect(unconverted).toContainText('acme/newsletter-signup')
  await page.getByLabel('Result').selectOption('excluded')
  await expect(main.locator('tr[data-outcome="excluded"]').filter({ hasText: '/2022/03/password-protected' }).first()).toBeVisible()
  await expect(main.locator('tr[data-outcome]:not([data-outcome="excluded"])')).toHaveCount(0)
  await noSeriousAxe(page)
  await page.getByRole('button', { name: 'Next: import into the live site' }).click()

  // ⑥ Cutover: the commit needs the password again
  await page.getByLabel(/I've checked the report/).check()
  await page.getByLabel('Your password').fill(password)
  await page.getByRole('button', { name: 'Import into the live site' }).click()
  await expect(main.getByText('Imported into the live site.')).toBeVisible({ timeout: 300_000 })
  await expect(main.getByText(/old URLs checked on the live site: \d+ answer, 0 missing/)).toBeVisible({ timeout: 120_000 })
  await noSeriousAxe(page)

  // The live site: the static front page, and an old post URL redirects to it.
  await page.goto(`${url}/`)
  await expect(page).toHaveTitle('Fixture Site – A WordPress site for import tests')
  const res = await page.goto(`${url}/2019/02/hello-rust/`)
  expect(res?.status()).toBe(200)
  await expect(page.getByRole('heading', { level: 1 })).toContainText('Hello')
})
