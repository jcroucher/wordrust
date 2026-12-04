// M1 content DoD (docs/definition-of-done.md 1.3 and 1.10), against the real
// server from global-setup.ts (`cms serve` runs the job worker too):
// - content/schedule: a scheduled post is published by the scheduler job;
// - seo/sitemap-feeds: the sitemap and feeds are well-formed XML with the
//   required elements, and a slug change leaves a 301;
// - content/menus: a menu built in the admin replaces the header navigation.
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

async function apiLogin(request: APIRequestContext): Promise<string> {
  const res = await request.post('/api/v1/auth/login', { data: { email, password } })
  expect(res.ok()).toBe(true)
  return (await res.json()).csrf_token
}

async function create(request: APIRequestContext, csrf: string, type: string, body: object) {
  const res = await request.post(`/api/v1/objects/${type}`, { data: body, headers: { 'X-CSRF-Token': csrf } })
  expect(res.status(), await res.text()).toBe(201)
  return res.json()
}

async function adminLogin(page: Page) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
}

/** Parses XML in the browser; returns the root name and any parser error. */
async function parseXml(page: Page, text: string) {
  return page.evaluate((xml) => {
    const doc = new DOMParser().parseFromString(xml, 'application/xml')
    const error = doc.getElementsByTagName('parsererror')[0]?.textContent ?? null
    const names = Array.from(doc.getElementsByTagName('*')).map((e) => e.localName)
    return { root: doc.documentElement.localName, ns: doc.documentElement.namespaceURI, error, names }
  }, text)
}

test('content/schedule: a scheduled post goes live within a minute of its time', async ({ request }) => {
  test.setTimeout(150_000)
  const csrf = await apiLogin(request)
  const stamp = Date.now().toString(36)
  const at = new Date(Date.now() + 5_000).toISOString()
  const post = await create(request, csrf, 'core.article', { title: `Scheduled ${stamp}`, status: 'scheduled', published_at: at })
  expect(post.status).toBe('scheduled')
  expect((await request.get(post.path)).status()).toBe(404)

  // The scheduler runs every minute: wait for the status to flip.
  await expect
    .poll(async () => (await (await request.get(`/api/v1/objects/core.article/${post.id}`)).json()).status, { timeout: 75_000, intervals: [2_000] })
    .toBe('published')
  const live = await request.get(post.path)
  expect(live.status()).toBe(200)
  expect(await live.text()).toContain(`Scheduled ${stamp}`)
})

test('seo/sitemap-feeds: sitemap and feeds validate; slug changes redirect', async ({ page, request }) => {
  const csrf = await apiLogin(request)
  const stamp = Date.now().toString(36)
  const post = await create(request, csrf, 'core.article', { title: `Feed me ${stamp} & more`, status: 'published' })
  const hidden = await create(request, csrf, 'core.article', { title: `Hidden ${stamp}`, status: 'published', noindex: true })
  await page.goto('/')

  const index = await request.get('/sitemap.xml')
  expect(index.ok()).toBe(true)
  expect(index.headers()['content-type']).toContain('application/xml')
  const parsed = await parseXml(page, await index.text())
  expect(parsed.error).toBeNull()
  expect(parsed.root).toBe('sitemapindex')
  expect(parsed.ns).toBe('http://www.sitemaps.org/schemas/sitemap/0.9')
  const locs = [...(await index.text()).matchAll(/<loc>([^<]+)<\/loc>/g)].map((m) => m[1]!)
  expect(locs.length).toBeGreaterThan(1)
  const urls: string[] = []
  for (const loc of locs) {
    const res = await request.get(new URL(loc).pathname)
    expect(res.ok(), loc).toBe(true)
    const text = await res.text()
    const doc = await parseXml(page, text)
    expect(doc.error, loc).toBeNull()
    expect(doc.root).toBe('urlset')
    expect(doc.names.filter((n) => n === 'url').length).toBe(doc.names.filter((n) => n === 'loc').length)
    urls.push(...[...text.matchAll(/<loc>([^<]+)<\/loc>/g)].map((m) => new URL(m[1]!).pathname))
  }
  expect(urls).toContain(post.path)
  expect(urls).not.toContain(hidden.path)

  for (const [path, root, required] of [
    ['/feed', 'rss', ['channel', 'title', 'link', 'description', 'item', 'guid', 'pubDate']],
    ['/feed/atom', 'feed', ['id', 'title', 'updated', 'author', 'entry', 'link']],
  ] as const) {
    const res = await request.get(path)
    expect(res.ok()).toBe(true)
    const text = await res.text()
    const doc = await parseXml(page, text)
    expect(doc.error, path).toBeNull()
    expect(doc.root).toBe(root)
    for (const r of required) expect(doc.names, `${path} has <${r}>`).toContain(r)
    expect(text).toContain(`Feed me ${stamp} &amp; more`)
  }

  // The post's page carries the feed links; the noindex post says so.
  await page.goto(hidden.path)
  await expect(page.locator('meta[name="robots"]')).toHaveAttribute('content', 'noindex')
  await expect(page.locator('link[type="application/rss+xml"]')).toHaveAttribute('href', '/feed')

  // A slug change leaves a 301 from the old URL.
  const res = await request.patch(`/api/v1/objects/core.article/${post.id}`, {
    data: { version: post.version, slug: `moved-${stamp}` },
    headers: { 'X-CSRF-Token': csrf },
  })
  expect(res.ok()).toBe(true)
  const moved = await res.json()
  const old = await request.get(post.path, { maxRedirects: 0 })
  expect(old.status()).toBe(301)
  expect(old.headers()['location']).toBe(moved.path)
})

test('content/menus: a menu built in the admin replaces the header navigation', async ({ page, request }) => {
  const csrf = await apiLogin(request)
  const stamp = Date.now().toString(36)
  const about = await create(request, csrf, 'core.page', { title: `About ${stamp}`, status: 'published' })
  const team = await create(request, csrf, 'core.page', { title: `Team ${stamp}`, status: 'published' })

  await adminLogin(page)
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Menus' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Menus' })).toBeVisible()
  await page.getByLabel('New menu name').fill(`Main ${stamp}`)
  await page.getByRole('button', { name: 'Create menu' }).click()
  await expect(page.getByLabel('Menu name', { exact: true })).toHaveValue(`Main ${stamp}`)

  await page.getByLabel('Item', { exact: true }).selectOption({ label: `About ${stamp}` })
  await page.getByRole('button', { name: 'Add to menu' }).click()
  await page.getByLabel('Item', { exact: true }).selectOption({ label: `Team ${stamp}` })
  await page.getByLabel('Label (optional)').fill('Our team')
  await page.getByRole('button', { name: 'Add to menu' }).click()
  await page.getByRole('button', { name: /^Indent.*Our team/ }).click()
  await page.getByLabel('Link to').selectOption('url')
  await page.getByLabel('URL', { exact: true }).fill('https://example.org/docs')
  await page.getByLabel('Label', { exact: true }).fill('Docs')
  await page.getByRole('button', { name: 'Add to menu' }).click()
  await page.getByRole('button', { name: 'Save menu' }).click()
  await expect(page.locator('#main .alert--success', { hasText: 'Menu saved.' })).toBeVisible()
  await page.getByLabel('Main navigation').selectOption({ label: `Main ${stamp}` })

  const violations = (await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']).analyze()).violations
    .filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .map((v) => v.id)
  expect(violations).toEqual([])

  // The public header shows the menu, nested, instead of the page list.
  await expect
    .poll(async () => (await request.get('/')).text(), { timeout: 10_000 })
    .toContain('site-nav__sub')
  await page.goto('/')
  const nav = page.getByRole('navigation', { name: 'Main' })
  await expect(nav.getByRole('link', { name: `About ${stamp}` })).toHaveAttribute('href', about.path)
  await expect(nav.locator('.site-nav__sub').getByRole('link', { name: 'Our team' })).toHaveAttribute('href', team.path)
  await expect(nav.getByRole('link', { name: 'Docs' })).toHaveAttribute('href', 'https://example.org/docs')

  // Trashing a page drops it from the menu.
  const res = await request.delete(`/api/v1/objects/core.page/${team.id}`, { headers: { 'X-CSRF-Token': csrf } })
  expect(res.status()).toBe(204)
  await page.goto('/')
  await expect(nav.getByRole('link', { name: 'Our team' })).toHaveCount(0)

  // Leave the header as other specs expect it.
  const cleared = await request.put('/api/v1/menu-locations/primary', { data: { menu_id: null }, headers: { 'X-CSRF-Token': csrf } })
  expect(cleared.ok()).toBe(true)
})
