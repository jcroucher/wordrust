// DoD 7.3 (E16b-10): design-from-URL output contains no remote assets or
// verbatim copy. A small public "brand site" is served by this test; it is
// captured as a public site (robots.txt honoured, login pages skipped),
// turned into an original theme for a differently named site, and checked:
// no remote asset, no fetched file, no copied text or CSS, no brand. A
// lookalike site name is refused. The theme then serves accessibly.
import AxeBuilder from '@axe-core/playwright'
import { execFile, execFileSync, spawnSync } from 'node:child_process'
import { promisify } from 'node:util'
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { createServer, type Server } from 'node:http'
import type { AddressInfo } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { expect, test, type APIRequestContext } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const password = process.env.E2E_PASSWORD!
const root = resolve(import.meta.dirname, '../../..')
const cms = process.env.E2E_CMS_BIN!
const env = () => ({ ...process.env, CMS_DATA_DIR: process.env.E2E_DATA_DIR, CMS_DATABASE_URL: process.env.E2E_DATABASE_URL })
const BRAND_TEXT = 'Acme Widgets crafts the finest hand built brass widgets for discerning collectors across the whole wide world'
const BRAND_CSS = '.acme-hero { background: linear-gradient(135deg, #ff6a00 0%, #ee0979 100%); padding: 6rem 2rem; color: #fff; }'
const PNG = Buffer.from('89504e470d0a1a0a0000000d4948445200000001000000010806000000' + '1f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082', 'hex')

let server: Server
let site = ''
let api: APIRequestContext

function page(title: string, body: string): string {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>${title} | Acme Widgets</title>
<meta property="og:site_name" content="Acme Widgets"><link rel="stylesheet" href="/style.css"></head>
<body><header><a href="/" class="site-title">Acme Widgets</a><nav><a href="/">Home</a> <a href="/about">About</a></nav></header>
<main>${body}</main><footer><p>Acme Widgets</p><nav><a href="/about">About</a></nav></footer></body></html>`
}

test.beforeAll(async () => {
  server = createServer((req, res) => {
    const send = (type: string, body: string | Buffer, status = 200) => {
      res.writeHead(status, { 'content-type': type })
      res.end(body)
    }
    switch (req.url) {
      case '/robots.txt':
        return send('text/plain', 'User-agent: *\nDisallow: /private\n')
      case '/style.css':
        return send('text/css', `body { font-family: Georgia, serif; background: #fffaf0; color: #222; margin: 0; }\n${BRAND_CSS}\n.card-grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: 2rem; }`)
      case '/widget.png':
        return send('image/png', PNG)
      case '/':
        return send('text/html', page('Home', `<section class="acme-hero"><h1 style="font-size:56px">Brass widgets</h1><p>${BRAND_TEXT}</p></section>
<div class="card-grid">${[1, 2, 3].map((n) => `<article><img src="/widget.png" alt="Widget ${n}"><h2>Widget ${n}</h2><p>${BRAND_TEXT}</p></article>`).join('')}</div>`))
      case '/about':
        return send('text/html', page('About', `<h1>About us</h1><p>${BRAND_TEXT}</p><blockquote>Widgets are forever.</blockquote>`))
      case '/login':
        return send('text/html', page('Log in', '<form><label>Password <input type="password"></label></form>'))
      case '/private/catalogue':
        return send('text/html', page('Catalogue', '<p>Members only.</p>'))
      default:
        return send('text/plain', 'not found', 404)
    }
  })
  await new Promise<void>((ok) => server.listen(0, '127.0.0.1', ok))
  site = `http://127.0.0.1:${(server.address() as AddressInfo).port}`
  api = await adminApi()
})

test.afterAll(async () => {
  server?.close()
  if (!api) return
  const themes = await (await api.get('/api/v1/appearance/themes')).json()
  if (themes.active !== 'default') {
    expect((await api.post('/api/v1/auth/step-up', { data: { password } })).ok()).toBe(true)
    expect((await api.post('/api/v1/appearance/theme', { data: { theme: 'default' } })).ok()).toBe(true)
  }
  await api.dispose()
})

/** Every file under `dir`, as text. */
function files(dir: string): [string, string][] {
  const out: [string, string][] = []
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) out.push(...files(p))
    else out.push([p, readFileSync(p, 'latin1')])
  }
  return out
}

test('design-from-URL copies nothing and refuses a lookalike', async ({ browser }) => {
  const work = mkdtempSync(join(tmpdir(), 'design-'))
  const capture = join(work, 'capture.json')
  // Async: this process serves the brand site while the capture runs.
  await promisify(execFile)('node', ['capture/capture.mjs', '--public-site', '--delay-ms', '100', '--width', '375,1440', '--out', capture, `${site}/`, `${site}/about`, `${site}/private/catalogue`, `${site}/login`], { cwd: join(root, 'e2e') })
  const captured = JSON.parse(readFileSync(capture, 'utf8'))
  expect(captured.pages.map((p: { url: string }) => p.url)).toEqual([`${site}/`, `${site}/about`])
  expect(captured.skipped).toEqual(
    expect.arrayContaining([
      { url: `${site}/private/catalogue`, reason: 'disallowed by robots.txt' },
      { url: `${site}/login`, reason: 'a login form' },
    ]),
  )

  // A lookalike name is refused before anything is made.
  const lookalike = spawnSync(cms, ['theme', 'design', '--capture', capture, '--site-name', 'Acme Widgetz', '--out', join(work, 'nope')], { cwd: root, env: env() })
  expect(lookalike.status).not.toBe(0)
  expect(lookalike.stderr.toString()).toContain('too close to the source')
  expect(existsSync(join(work, 'nope'))).toBe(false)

  // An original theme for a differently named site.
  const themes = join(process.env.E2E_DATA_DIR!, 'site', 'themes')
  mkdirSync(themes, { recursive: true })
  const out = join(themes, 'harbour-design')
  if (!existsSync(out)) {
    const printed = execFileSync(cms, ['theme', 'design', '--capture', capture, '--site-name', 'Harbour Bakery', '--out', out, '--name', 'Harbour design'], { cwd: root, env: env() }).toString()
    for (const check of ['no remote assets', 'no fetched files', 'no copied text', 'no copied CSS', 'no brand']) expect(printed).toContain(`pass ${check}`)
  }
  // Independently of the tool's own checks: nothing of the source is in it.
  const sentence = BRAND_TEXT.split(' ').slice(0, 8).join(' ').toLowerCase()
  for (const [path, text] of files(out)) {
    if (path.endsWith('design-source.json') || path.endsWith('conversion-report.json')) continue
    const lower = text.toLowerCase()
    expect(lower, path).not.toContain('acme')
    expect(lower, path).not.toContain(sentence)
    expect(text, path).not.toContain(site)
    expect(text, path).not.toMatch(/url\(\s*['"]?https?:/i)
    expect(text, path).not.toContain('linear-gradient(135deg, #ff6a00')
  }
  expect(files(out).some(([, t]) => t === PNG.toString('latin1'))).toBe(false)
  const report = JSON.parse(readFileSync(join(out, 'conversion-report.json'), 'utf8'))
  expect(report.source.path).toBe('design-from-url')
  expect(report.safety.every((c: { passed: boolean }) => c.passed)).toBe(true)

  // It serves, accessibly.
  expect((await api.post('/api/v1/auth/step-up', { data: { password } })).ok()).toBe(true)
  const res = await api.post('/api/v1/appearance/theme', { data: { theme: 'harbour-design' } })
  expect(res.ok(), await res.text()).toBe(true)
  const visitor = await (await browser.newContext()).newPage()
  await visitor.goto('/')
  const { violations } = await new AxeBuilder({ page: visitor }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']).analyze()
  expect(violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
})
