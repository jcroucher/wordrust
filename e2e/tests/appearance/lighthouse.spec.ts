// DoD 1.8 (E06-09): Lighthouse ≥ 90 in every category on the M1 fixture
// routes, under both themes. axe runs on the same routes in
// switch-theme.spec.ts. Runs only with LIGHTHOUSE=1 (the CI "lighthouse"
// job): it downloads Lighthouse and takes a few minutes.
import { expect, test, chromium, type APIRequestContext } from '@playwright/test'
import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { adminApi } from '../helpers/mailbox'

const LIGHTHOUSE = 'lighthouse@13.4.1'
const MIN = Number(process.env.LIGHTHOUSE_MIN ?? '0.9')
const out = resolve(import.meta.dirname, '../../test-results/lighthouse')
const password = process.env.E2E_PASSWORD!
const doc = (text: string) => ({ type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text }] }] })

test.skip(!process.env.LIGHTHOUSE, 'set LIGHTHOUSE=1 to run Lighthouse')
test.setTimeout(20 * 60_000)

async function useTheme(api: APIRequestContext, theme: string) {
  const list = await (await api.get('/api/v1/appearance/themes')).json()
  if (list.active === theme) return
  expect((await api.post('/api/v1/auth/step-up', { data: { password } })).ok()).toBe(true)
  const res = await api.post('/api/v1/appearance/theme', { data: { theme } })
  expect(res.ok(), await res.text()).toBe(true)
}

test('Lighthouse ≥ 90 on the fixture routes under both themes', async () => {
  const api = await adminApi()
  const cat = await (await api.post('/api/v1/terms/core.category', { data: { name: 'Lighthouse' } })).json()
  const long = 'A calm paragraph about the coast, the tides and the light at the end of the day. '.repeat(12)
  let postPath = ''
  for (let i = 1; i <= 3; i++) {
    const res = await api.post('/api/v1/objects/core.article', {
      data: { title: `Lighthouse post ${i}`, status: 'published', body: doc(long), categories: [cat.id], excerpt: 'A walk along the coast.' },
    })
    expect(res.ok()).toBe(true)
    postPath = (await res.json()).path
  }
  const page = await (await api.post('/api/v1/objects/core.page', { data: { title: 'About this site', status: 'published', body: doc(long) } })).json()
  const routes: { path: string; categories: string[] }[] = [
    { path: '/', categories: ['performance', 'accessibility', 'best-practices', 'seo'] },
    { path: postPath, categories: ['performance', 'accessibility', 'best-practices', 'seo'] },
    { path: page.path, categories: ['performance', 'accessibility', 'best-practices', 'seo'] },
    { path: `/category/${cat.slug}`, categories: ['performance', 'accessibility', 'best-practices', 'seo'] },
    // Search results are noindex on purpose, so SEO isn't scored there.
    { path: '/search?q=coast', categories: ['performance', 'accessibility', 'best-practices'] },
  ]
  mkdirSync(out, { recursive: true })
  const failures: string[] = []
  for (const theme of ['default', 'ledger']) {
    await useTheme(api, theme)
    for (const r of routes) {
      const file = join(out, `${theme}${r.path.replace(/[^a-z0-9]+/gi, '-')}.json`)
      execFileSync(
        'npx',
        [
          '--yes', LIGHTHOUSE, `${process.env.CMS_URL}${r.path}`,
          '--quiet', '--output=json', `--output-path=${file}`,
          `--only-categories=${r.categories.join(',')}`,
          '--chrome-flags=--headless=new --no-sandbox',
          ...(process.env.LIGHTHOUSE_PRESET === 'desktop' ? ['--preset=desktop'] : []),
        ],
        { env: { ...process.env, CHROME_PATH: chromium.executablePath() }, stdio: ['ignore', 'ignore', 'inherit'], timeout: 180_000 },
      )
      const report = JSON.parse(readFileSync(file, 'utf8'))
      for (const [id, c] of Object.entries(report.categories as Record<string, { score: number | null }>)) {
        const line = `${theme} ${r.path} ${id}: ${c.score === null ? 'n/a' : Math.round(c.score * 100)}`
        console.log(line)
        if (c.score === null || c.score < MIN) failures.push(line)
      }
    }
  }
  await useTheme(api, 'default')
  await api.dispose()
  expect(failures, `below ${MIN * 100}; reports in ${out}`).toEqual([])
})
