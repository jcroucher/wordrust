// Builds the admin and the `cms` binary, creates a fresh database and data dir,
// creates an admin user and an OAuth client, zips the fixture uploads, and starts `cms serve` on a
// free port. Returns the teardown. Values for the tests travel in env vars,
// which Playwright passes on to its workers.
import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { existsSync, mkdtempSync, rmSync, statSync, readdirSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { SECRET_KEY, startStandIn, WEBHOOK_SECRET } from './stripe-standin'

const root = resolve(import.meta.dirname, '..')
const env = { ...process.env, PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH}` }
const db = process.env.E2E_DB ?? 'wordrust_e2e'
// Locally: the Unix socket in /tmp as the OS user. CI: PGHOST/PGUSER/PGPASSWORD
// point at a Postgres service (dropdb/createdb read the same variables).
const pgHost = process.env.PGHOST ?? '/tmp'
const user = process.env.PGUSER ?? process.env.USER ?? 'postgres'

function databaseUrl(name: string): string {
  const password = process.env.PGPASSWORD ? `:${encodeURIComponent(process.env.PGPASSWORD)}` : ''
  if (pgHost.startsWith('/')) return `postgres://${user}${password}@localhost/${name}?host=${pgHost}`
  const port = process.env.PGPORT ?? '5432'
  return `postgres://${user}${password}@${pgHost}:${port}/${name}`
}

function run(cmd: string, args: string[], opts: { cwd?: string; env?: NodeJS.ProcessEnv } = {}) {
  execFileSync(cmd, args, { cwd: opts.cwd ?? root, env: opts.env ?? env, stdio: 'inherit' })
}

/** Newest mtime under `dir`, ignoring build output and dependencies. */
function newest(dir: string): number {
  let max = 0
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (['node_modules', 'dist', 'test-results', 'e2e'].includes(e.name)) continue
    const p = join(dir, e.name)
    max = Math.max(max, e.isDirectory() ? newest(p) : statSync(p).mtimeMs)
  }
  return max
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

async function waitReady(url: string, server: ChildProcess) {
  const deadline = Date.now() + 60_000
  while (Date.now() < deadline) {
    if (server.exitCode !== null) throw new Error(`cms serve exited with ${server.exitCode}`)
    try {
      if ((await fetch(`${url}/readyz`)).ok) return
    } catch {
      // not listening yet
    }
    await new Promise((r) => setTimeout(r, 250))
  }
  throw new Error('cms serve did not become ready within 60 s')
}

export default async function globalSetup() {
  // 1. Build the admin when dist is missing or older than its sources.
  const admin = join(root, 'admin')
  const dist = join(admin, 'dist', 'index.html')
  if (!existsSync(join(admin, 'node_modules'))) run('npm', ['ci'], { cwd: admin })
  if (!existsSync(dist) || statSync(dist).mtimeMs < newest(admin)) run('npm', ['run', 'build'], { cwd: admin })

  // 2. Build cms.
  run('cargo', ['build', '-q', '-p', 'cms'])
  const cms = join(root, 'target', 'debug', 'cms')

  // 3. Fresh database and data dir.
  run('dropdb', ['-h', pgHost, '--if-exists', '--force', db])
  run('createdb', ['-h', pgHost, db])
  const work = mkdtempSync(join(tmpdir(), 'wordrust-e2e-'))
  const port = await freePort()
  const url = `http://127.0.0.1:${port}`
  // The commerce specs pay on a stand-in for Stripe Checkout (stripe-standin.ts).
  const stripe = await startStandIn(() => url)
  const cmsEnv = {
    ...env,
    CMS_DATABASE_URL: databaseUrl(db),
    CMS_DATA_DIR: join(work, 'data'),
    CMS_BIND: `127.0.0.1:${port}`,
    CMS_BASE_URL: url,
    RUST_LOG: process.env.RUST_LOG ?? 'warn',
    // No outbound request to the release feed from tests.
    CMS_UPDATE_CHECK: 'off',
    CMS_STRIPE_API: stripe.url,
  }
  run(cms, ['migrate'], { env: cmsEnv })
  const email = 'admin@e2e.test'
  const password = 'e2e-admin-password-1'
  run(cms, ['user', 'create', '--email', email, '--name', 'E2E Admin', '--role', 'admin', '--password', password], { env: cmsEnv })
  // An OAuth client for auth/oauth-consent.spec, added by hand as an operator would.
  const oauthRedirect = 'https://client.example/callback'
  run(cms, ['oauth', 'client-add', '--id', 'e2e-client', '--name', 'E2E Client', '--redirect-uri', oauthRedirect], { env: cmsEnv })

  // 4. The uploads zip, as a WordPress user would make it from wp-content/uploads.
  const zip = join(work, 'uploads.zip')
  run('zip', ['-qr', zip, '.'], { cwd: join(root, 'fixtures', 'wp', 'uploads') })

  // 5. Start the server.
  const server = spawn(cms, ['serve'], { cwd: root, env: cmsEnv, stdio: ['ignore', 'inherit', 'inherit'] })
  await waitReady(url, server)

  Object.assign(process.env, {
    CMS_URL: url,
    E2E_EMAIL: email,
    E2E_PASSWORD: password,
    E2E_OAUTH_CLIENT: 'e2e-client',
    E2E_OAUTH_REDIRECT: oauthRedirect,
    E2E_WXR: join(root, 'fixtures', 'wp', 'basic-site.xml'),
    E2E_WP_SITE: join(root, 'fixtures', 'wp-site', 'site.xml'),
    E2E_WP_SITE_USERS: join(root, 'fixtures', 'wp-site', 'users.json'),
    E2E_WP_SITE_DUMP: join(root, 'fixtures', 'wp-site', 'site.sql'),
    E2E_WP_PLUGINS: join(root, 'fixtures', 'wp-plugins'),
    E2E_PLUGIN_FIXTURES: join(root, 'fixtures', 'plugins'),
    E2E_UPLOADS_ZIP: zip,
    E2E_DATABASE_URL: cmsEnv.CMS_DATABASE_URL,
    // ops/export-import.spec runs the same binary against the same data root.
    E2E_DATA_DIR: cmsEnv.CMS_DATA_DIR,
    E2E_CMS_BIN: cms,
    E2E_STRIPE: stripe.url,
    E2E_STRIPE_SECRET_KEY: SECRET_KEY,
    E2E_STRIPE_WEBHOOK_SECRET: WEBHOOK_SECRET,
    E2E_WOO_STORE: join(root, 'fixtures', 'woo-store'),
  })

  return async () => {
    server.kill('SIGTERM')
    await stripe.close()
    await new Promise((r) => (server.exitCode !== null ? r(null) : server.once('exit', r)))
    rmSync(work, { recursive: true, force: true })
    if (!process.env.E2E_KEEP_DB) run('dropdb', ['-h', pgHost, '--if-exists', '--force', db])
  }
}
