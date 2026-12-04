// M1 DoD 1.9 (docs/definition-of-done.md): `cms export` → `cms import`
// reproduces the site. Content, URLs, media bytes, history (revisions and the
// site repo) and the release pointer of the server from global-setup.ts are
// exported with the real binary, imported into a new database and data root
// ("a fresh host"), served by a second `cms serve`, and compared.
import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { expect, request as pwRequest, test, type APIRequestContext } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const cms = process.env.E2E_CMS_BIN!
const pgHost = process.env.PGHOST ?? '/tmp'
const db = 'wordrust_ops_e2e_import'

function databaseUrl(name: string): string {
  const url = new URL(process.env.E2E_DATABASE_URL!)
  url.pathname = `/${name}`
  return url.toString()
}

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

async function login(request: APIRequestContext): Promise<string> {
  const res = await request.post('/api/v1/auth/login', { data: { email, password } })
  expect(res.ok(), await res.text()).toBe(true)
  return (await res.json()).csrf_token
}

const root = resolve(import.meta.dirname, '../../..')
const jpeg = readFileSync(join(root, 'fixtures/wp/uploads/2024/03/ferris.jpg'))

test('ops/export-import: export → import on a fresh host reproduces the site', async ({ request }) => {
  test.setTimeout(240_000)
  const csrf = await login(request)
  const stamp = Date.now().toString(36)
  const headers = { 'X-CSRF-Token': csrf }

  // Content with history, media and a redirect.
  const upload = await request.post('/api/v1/media', {
    headers,
    multipart: { file: { name: `ferris-${stamp}.jpg`, mimeType: 'image/jpeg', buffer: jpeg } },
  })
  // 200 when an earlier spec already uploaded the same bytes (deduplicated).
  expect([200, 201], await upload.text()).toContain(upload.status())
  const media = await upload.json()
  const created = await request.post('/api/v1/objects/core.article', {
    headers,
    data: { title: `Portable ${stamp}`, status: 'published' },
  })
  expect(created.status(), await created.text()).toBe(201)
  const post = await created.json()
  const edited = await request.patch(`/api/v1/objects/core.article/${post.id}`, {
    headers,
    data: { title: `Portable again ${stamp}`, version: post.version },
  })
  expect(edited.ok(), await edited.text()).toBe(true)
  const rule = await request.post('/api/v1/redirects', { headers, data: { source: `/gone-${stamp}`, target: post.path } })
  expect(rule.status(), await rule.text()).toBe(201)

  const paths = [post.path, `/gone-${stamp}`, media.url, '/sitemap.xml', '/feed']
  const before = new Map<string, { status: number; body: Buffer }>()
  for (const p of paths) {
    const r = await request.get(p, { maxRedirects: 0 })
    before.set(p, { status: r.status(), body: await r.body() })
  }
  const revisions = await (await request.get(`/api/v1/objects/core.article/${post.id}/revisions`)).text()

  // Export with the real binary, against the running site.
  const work = mkdtempSync(join(tmpdir(), 'wordrust-e2e-export-'))
  const bundle = join(work, 'site.zip')
  const env = {
    ...process.env,
    CMS_DATABASE_URL: process.env.E2E_DATABASE_URL!,
    CMS_DATA_DIR: process.env.E2E_DATA_DIR!,
    RUST_LOG: 'warn',
  }
  execFileSync(cms, ['export', '--out', bundle], { env, cwd: root, stdio: 'inherit' })

  // A fresh host: an empty database and data root.
  execFileSync('dropdb', ['-h', pgHost, '--if-exists', '--force', db])
  execFileSync('createdb', ['-h', pgHost, db])
  const port = await freePort()
  const url = `http://127.0.0.1:${port}`
  const env2 = { ...env, CMS_DATABASE_URL: databaseUrl(db), CMS_DATA_DIR: join(work, 'data'), CMS_BIND: `127.0.0.1:${port}`, CMS_BASE_URL: process.env.CMS_URL! }
  execFileSync(cms, ['import', bundle], { env: env2, cwd: root, stdio: 'inherit' })
  let server: ChildProcess | undefined
  try {
    server = spawn(cms, ['serve'], { env: env2, cwd: root, stdio: ['ignore', 'inherit', 'inherit'] })
    await expect.poll(async () => (await fetch(`${url}/readyz`).catch(() => null))?.ok ?? false, { timeout: 60_000 }).toBe(true)
    const fresh = await pwRequest.newContext({ baseURL: url })

    // Same URLs, same answers, same bytes (redirects included).
    for (const p of paths) {
      const r = await fresh.get(p, { maxRedirects: 0 })
      expect(r.status(), p).toBe(before.get(p)!.status)
      expect((await r.body()).equals(before.get(p)!.body), p).toBe(true)
    }
    // Passwords travel, sessions don't: log in again, history is there.
    await login(fresh)
    expect(await (await fresh.get(`/api/v1/objects/core.article/${post.id}/revisions`)).text()).toBe(revisions)
    const releases = await (await fresh.get('/api/v1/releases')).json()
    const original = await (await request.get('/api/v1/releases')).json()
    expect(releases.active_id).toBe(original.active_id)
    await fresh.dispose()
  } finally {
    server?.kill('SIGTERM')
    if (server && server.exitCode === null) await new Promise((r) => server!.once('exit', r))
    rmSync(work, { recursive: true, force: true })
    execFileSync('dropdb', ['-h', pgHost, '--if-exists', '--force', db])
  }
})
