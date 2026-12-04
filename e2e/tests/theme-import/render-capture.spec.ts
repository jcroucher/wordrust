// DoD 7.2 (E16b-08, E16b-09): Twenty Twenty-One converts through
// render-capture. Its capture (fixtures/theme-capture, made from the theme
// running in WordPress) becomes an original theme with a gap report; the
// theme, switched to through a release, serves every route with no serious
// axe issues. The capture tool itself runs here too, against a page this
// server renders, so it is exercised on every build.
import AxeBuilder from '@axe-core/playwright'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const password = process.env.E2E_PASSWORD!
const root = resolve(import.meta.dirname, '../../..')
const cmsEnv = () => ({ ...process.env, CMS_DATA_DIR: process.env.E2E_DATA_DIR, CMS_DATABASE_URL: process.env.E2E_DATABASE_URL })
let api: APIRequestContext

test.beforeAll(async () => {
  api = await adminApi()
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

async function serious(page: Page, path: string) {
  await page.goto(path)
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  return violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${path}: ${v.id}`)
}

test('Twenty Twenty-One converts through render-capture, with a gap report', async ({ browser }) => {
  const themes = join(process.env.E2E_DATA_DIR!, 'site', 'themes')
  mkdirSync(themes, { recursive: true })
  const out = join(themes, 'inspired-by-tt1')
  if (!existsSync(out)) {
    const printed = execFileSync(process.env.E2E_CMS_BIN!, ['theme', 'generate', '--capture', join(root, 'fixtures/theme-capture/twentytwentyone.capture.json'), '--out', out, '--name', 'Inspired by TT1'], { cwd: root, env: cmsEnv() }).toString()
    expect(printed).toContain('gap:')
  }
  const report = JSON.parse(readFileSync(join(out, 'conversion-report.json'), 'utf8'))
  expect(report.source.path).toBe('render-capture')
  expect(report.summary.unmapped).toBe(0)
  expect(report.not_migrated.length).toBeGreaterThan(0)

  expect((await api.post('/api/v1/auth/step-up', { data: { password } })).ok()).toBe(true)
  const res = await api.post('/api/v1/appearance/theme', { data: { theme: 'inspired-by-tt1' } })
  expect(res.ok(), await res.text()).toBe(true)
  const visitor = await (await browser.newContext()).newPage()
  const problems: string[] = []
  for (const path of ['/', '/search?q=a', '/no-such-page']) problems.push(...(await serious(visitor, path)))
  expect(problems).toEqual([])
  await expect(visitor.locator('header.wp-header')).toBeVisible()
})

test('the capture tool measures a page without keeping its text', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'capture-'))
  const file = join(dir, 'capture.json')
  execFileSync('node', ['capture/capture.mjs', '--out', file, '--width', '375,1440', `${process.env.CMS_URL}/`], { cwd: join(root, 'e2e') })
  const capture = JSON.parse(readFileSync(file, 'utf8'))
  const page = capture.pages[0]
  expect(page.widths.map((w: { viewport: number }) => w.viewport)).toEqual([375, 1440])
  expect(page.widths[1].landmarks.map((l: { kind: string }) => l.kind)).toContain('main')
  expect(Object.keys(page.widths[1].colors.text).length).toBeGreaterThan(0)
  expect(page.safety.text.length).toBeGreaterThan(0)
  // Hashes only: no page text in the capture.
  const home = await (await api.get('/')).text()
  const title = /<title>([^<]+)<\/title>/.exec(home)![1]
  expect(JSON.stringify(capture.pages[0].widths)).not.toContain(title)
})
