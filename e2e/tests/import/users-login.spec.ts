// E14-10 (M5 DoD 5.4): accounts imported from the M5 fixture's database dump
// sign in with the passwords they had in WordPress, whatever the hash format
// ($wp$2y$, phpass $P$), and are rehashed to argon2id at that first sign-in.
// The export imported alongside has no items, so this spec adds no content.
import { execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { expect, test, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const dump = process.env.E2E_WP_SITE_DUMP!
const people = JSON.parse(readFileSync(process.env.E2E_WP_SITE_USERS!, 'utf8')).users as { login: string; email: string; password: string; hash_format: string }[]

/** The stored hash, straight from the database. */
function storedHash(addr: string): string {
  return execFileSync('psql', [process.env.E2E_DATABASE_URL!, '-Atc', `SELECT password_hash FROM users WHERE email = '${addr.replace(/'/g, "''")}'`], { encoding: 'utf8' }).trim()
}

// Other specs share this database (import-and-edit imports an eddie@example.test
// of its own): leave no imported account behind.
test.afterAll(() => {
  const emails = people.map((u) => `'${u.email.replace(/'/g, "''")}'`).join(',')
  execFileSync('psql', [process.env.E2E_DATABASE_URL!, '-Atc', `DELETE FROM import_id_map WHERE source = 'https://fixture.example.test'; DELETE FROM users WHERE email IN (${emails})`])
})

async function login(page: Page, who: string, pw: string) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(who)
  await page.getByLabel('Password').fill(pw)
  await page.getByRole('button', { name: 'Log in' }).click()
}

test('imported WordPress users sign in with their WordPress passwords', async ({ page }) => {
  const dir = mkdtempSync(join(tmpdir(), 'users-login-'))
  const wxr = join(dir, 'empty.xml')
  writeFileSync(
    wxr,
    `<?xml version="1.0" encoding="UTF-8" ?>
<rss version="2.0" xmlns:wp="http://wordpress.org/export/1.2/"><channel><title>Fixture Site</title>
<wp:wxr_version>1.2</wp:wxr_version><wp:base_site_url>https://fixture.example.test</wp:base_site_url></channel></rss>`,
  )

  await login(page, email, password)
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: /Import/ }).click()
  await page.getByLabel('WordPress export file (.xml)').setInputFiles(wxr)
  await page.getByLabel('Users with their passwords (optional)').setInputFiles(dump)
  await page.getByRole('button', { name: 'Run import' }).click()
  await expect(page.locator('#main').getByText('Import finished.')).toBeVisible({ timeout: 90_000 })
  await page.getByRole('button', { name: 'Log out' }).click()

  for (const login_ of ['eddie', 'phil']) {
    const p = people.find((u) => u.login === login_)!
    expect(storedHash(p.email)).toMatch(p.hash_format === 'phpass' ? /^\$P\$/ : /^\$wp\$2y\$/)
    // A wrong password is refused and changes nothing.
    await login(page, p.email, `${p.password}!`)
    await expect(page.getByRole('alert')).toBeVisible()
    await login(page, p.email, p.password)
    await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
    expect(storedHash(p.email)).toMatch(/^\$argon2id\$/)
    await page.getByRole('button', { name: 'Log out' }).click()
  }

  // A subscriber isn't imported by default, so can't sign in.
  const mona = people.find((u) => u.login === 'mona')!
  await login(page, mona.email, mona.password)
  await expect(page.getByRole('alert')).toBeVisible()
  expect(storedHash(mona.email)).toBe('')
})
