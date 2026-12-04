// E14-04/05: the migration wizard on the M5 fixture site. The inventory
// matches the fixture's counts; renaming a field in the mapping is saved and
// is what the preview shows; a dry run imports into staging with that plan.
import { readFileSync } from 'node:fs'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!
const site = process.env.E2E_WP_SITE!

/** The WordPress id of the fixture item with this slug. */
function wpId(slug: string): string {
  for (const item of readFileSync(site, 'utf8').split('<item>').slice(1)) {
    if (item.includes(`<wp:post_name><![CDATA[${slug}]]></wp:post_name>`)) {
      const id = /<wp:post_id>(\d+)<\/wp:post_id>/.exec(item)?.[1]
      if (id) return id
    }
  }
  throw new Error(`no fixture item ${slug}`)
}

async function seriousAxeViolations(page: Page) {
  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  return violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${v.id}: ${v.help}`)
}

const count = (page: Page, term: string) =>
  page.locator('dl.counts > div').filter({ has: page.getByRole('term').filter({ hasText: new RegExp(`^${term}$`) }) }).getByRole('definition')

test('inventory, a renamed field in the preview, then a dry run', async ({ page }) => {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()

  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: /Import/ }).click()
  await page.getByRole('link', { name: 'the migration wizard' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Migrate from WordPress' })).toBeVisible()
  await page.getByLabel('WordPress export file (.xml)').setInputFiles(site)
  await page.getByRole('button', { name: 'Take stock' }).click()

  // ② Inventory: the fixture's counts, and what won't come over listed first.
  await expect(page.getByRole('heading', { name: 'What the export contains' })).toBeVisible()
  await expect(count(page, 'Published posts')).toHaveText('200')
  await expect(count(page, 'Published pages')).toHaveText('50')
  await expect(count(page, 'Media')).toHaveText('10')
  const cant = page.getByRole('region', { name: "What we can't bring over" })
  await expect(cant).toContainText('acme/pricing-table')
  await expect(cant).toContainText('[acme_map]')
  await expect(cant).toContainText('Unknown plugin “acme”')
  expect(await seriousAxeViolations(page)).toEqual([])

  // ③ Mapping: rename custom_rating → rating and save.
  await page.getByRole('button', { name: 'Next: mapping' }).click()
  await expect(page.getByRole('heading', { name: 'Where everything goes' })).toBeVisible()
  await expect(page.getByLabel('Target for post', { exact: true })).toHaveValue('core.article')
  const rename = page.getByLabel('Name for custom_rating in extra data')
  await expect(rename).toHaveValue('custom_rating')
  await rename.fill('rating')
  await page.getByRole('button', { name: 'Save plan' }).click()
  await expect(page.getByText('Mapping plan saved.')).toBeAttached()
  await expect(page.getByText('Unsaved changes')).toHaveCount(0)

  // The preview maps the real item with the saved plan.
  const id = wpId('serialized-meta')
  await page.getByLabel('or WordPress id').fill(id)
  await page.getByRole('button', { name: 'Preview' }).click()
  const item = page.locator(`[data-wp-id="${id}"]`)
  await expect(item).toContainText('core.article')
  await expect(item.getByRole('term').filter({ hasText: /^ext\.rating$/ })).toBeVisible()
  await expect(item.getByRole('term').filter({ hasText: /^ext\.custom_rating$/ })).toHaveCount(0)
  await expect(item).toContainText('Acme_Widget')
  expect(await seriousAxeViolations(page)).toEqual([])

  // A bad name is refused and shown on its row; the saved plan is untouched.
  await rename.fill('Not A Name')
  await page.getByRole('button', { name: 'Save plan' }).click()
  await expect(page.getByRole('alert')).toContainText('need fixing')
  await expect(page.locator('[data-key="custom_rating"] .field__error')).toBeVisible()

  await page.reload()
  await expect(page.getByLabel('Name for custom_rating in extra data')).toHaveValue('rating')

  // ④ Dry run with the saved plan, into staging.
  await page.getByRole('button', { name: 'Next: dry run' }).click()
  await expect(page.getByRole('heading', { name: 'Dry run into a staging site' })).toBeVisible()
  // Other specs share this database: compare the live site before and after.
  const liveTotal = async () => (await (await page.request.get('/api/v1/objects/core.article?limit=1')).json()).total as number
  const before = await liveTotal()
  await page.getByRole('button', { name: 'Start dry run' }).click()
  await expect(page.locator('.alert--success').getByText('Dry run finished.')).toBeVisible({ timeout: 90_000 })
  const posts = Number(await count(page, 'posts').innerText())
  expect(posts).toBeGreaterThanOrEqual(200)
  expect(await seriousAxeViolations(page)).toEqual([])
  // Production is untouched: the dry run added no posts to the live site.
  expect(await liveTotal()).toBe(before)
})
