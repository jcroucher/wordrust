// DoD 6.3 (E16a-09): publishing from the visual editor creates exactly one
// release, live at once for visitors, and queues exactly one repo commit for
// the builder (which makes it: crates/builder/tests/design_publish.rs). The
// draft is gone afterwards.
import { expect, test } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

test('publish makes one release and one commit', async ({ page, request }) => {
  const api = await adminApi()
  const releases = async () => (await (await api.get('/api/v1/releases')).json()).items.length as number
  const commitJobs = async () => {
    const jobs = await (await api.get('/api/v1/developer/jobs?limit=500')).json()
    return (jobs.items as { name: string }[]).filter((j) => j.name === 'builder.theme.commit').length
  }
  const releasesBefore = await releases()
  const commitsBefore = await commitJobs()

  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Design' }).click()
  await expect(page.getByRole('button', { name: 'Publish…' })).toBeDisabled()

  await page.getByRole('treeitem', { name: /Post list/ }).click()
  await page.getByRole('tab', { name: 'Style' }).click()
  await page.getByLabel('Padding, top and bottom').fill('{space.6}')
  await page.getByLabel('Padding, top and bottom').press('Enter')
  await expect(page.locator('.design__status')).toHaveText(/Draft saved/)

  await page.getByRole('button', { name: 'Publish…' }).click()
  const dialog = page.getByRole('region', { name: 'Publish these changes' })
  await expect(dialog.getByText('Element styles')).toBeVisible()
  await dialog.getByLabel('Your password').fill(password)
  await dialog.getByRole('button', { name: 'Publish', exact: true }).click()
  await expect(page.getByRole('status').filter({ hasText: 'Published as release' })).toBeVisible({ timeout: 30_000 })

  expect(await releases()).toBe(releasesBefore + 1)
  expect(await commitJobs()).toBe(commitsBefore + 1)
  const doc = await (await api.get('/api/v1/editor')).json()
  expect(doc.draft).toBeNull()
  await expect(page.locator('.design__status')).toHaveText('No changes')
  await expect(page.getByRole('button', { name: 'Publish…' })).toBeDisabled()

  // Live for a visitor, in the site's own stylesheet.
  const home = await (await request.get('/')).text()
  const href = /<link rel="stylesheet" href="([^"]+)"/.exec(home)![1]
  expect(href.startsWith('/_theme/')).toBe(true)
  const css = await (await request.get(href)).text()
  expect(css).toContain(':root [data-cms-id="home/posts"] { padding-block: var(--space-6); }')

  // It's in the release timeline as a design change.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Releases' }).click()
  await expect(page.getByText('Publish design changes: styles').first()).toBeVisible()
  await api.dispose()
})
