// E04-08 (taxonomy admin and term archives), against the real server from
// global-setup.ts: categories added in the admin (a parent and a child),
// /category/{slug} lists the posts of the term and its children with working
// pagination, an empty term is a 200 with an empty state, and renaming a
// term's slug leaves a 301. axe (WCAG 2.2 AA) on the admin screen and archive.
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

async function apiLogin(request: APIRequestContext): Promise<string> {
  const res = await request.post('/api/v1/auth/login', { data: { email, password } })
  expect(res.ok()).toBe(true)
  return (await res.json()).csrf_token
}

async function adminLogin(page: Page) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
}

async function seriousViolations(page: Page) {
  return (await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']).analyze()).violations
    .filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(' ')).join(', ')}`)
}

async function termByName(request: APIRequestContext, name: string) {
  const res = await request.get('/api/v1/terms/core.category')
  expect(res.ok()).toBe(true)
  const body = await res.json()
  const items: { id: string; name: string; slug: string; path: string }[] = body.items ?? body
  const term = items.find((t) => t.name === name)
  expect(term, `term ${name}`).toBeTruthy()
  return term!
}

test('content/taxonomy: categories from the admin, term archives with pagination and an empty state', async ({ page, request }) => {
  const csrf = await apiLogin(request)
  const stamp = Date.now().toString(36)
  const parentName = `Travel ${stamp}`
  const childName = `Italy ${stamp}`
  const emptyName = `Empty ${stamp}`

  await adminLogin(page)
  await page.goto('/admin/taxonomies/core.category')
  await expect(page.getByRole('heading', { level: 1, name: 'Categories' })).toBeVisible()
  for (const [name, parent] of [[parentName, null], [childName, parentName], [emptyName, null]] as const) {
    await page.getByLabel('Name').fill(name)
    if (parent) await page.getByLabel('Parent').selectOption({ label: parent })
    await page.getByRole('button', { name: 'Add category' }).click()
    await expect(page.getByRole('button', { name: `Edit ${name}`, exact: true })).toBeVisible()
  }
  expect(await seriousViolations(page)).toEqual([])

  const parent = await termByName(request, parentName)
  const child = await termByName(request, childName)
  const empty = await termByName(request, emptyName)

  // 11 posts in the child category: the parent's archive lists them (children
  // included) over two pages of 10.
  for (let i = 1; i <= 11; i++) {
    const res = await request.post('/api/v1/objects/core.article', {
      data: {
        title: `Postcard ${stamp} ${String(i).padStart(2, '0')}`,
        status: 'published',
        published_at: `2025-03-${String(i).padStart(2, '0')}T10:00:00Z`,
        categories: [child.id],
      },
      headers: { 'X-CSRF-Token': csrf },
    })
    expect(res.status(), await res.text()).toBe(201)
  }

  await page.goto(parent.path)
  await expect(page.getByRole('heading', { level: 1 })).toContainText(parentName)
  await expect(page.getByText(`Postcard ${stamp} 11`)).toBeVisible()
  await expect(page.getByText(`Postcard ${stamp} 01`)).toHaveCount(0)
  expect(await seriousViolations(page)).toEqual([])
  await page.locator('a[rel="next"]').click()
  await expect(page).toHaveURL(new RegExp(`${parent.path}\\?page=2$`))
  await expect(page.getByText(`Postcard ${stamp} 01`)).toBeVisible()
  await page.locator('a[rel="prev"]').click()
  await expect(page.getByText(`Postcard ${stamp} 11`)).toBeVisible()

  const res = await request.get(empty.path)
  expect(res.status()).toBe(200)
  await page.goto(empty.path)
  await expect(page.getByRole('heading', { level: 1 })).toContainText(emptyName)
  await expect(page.getByText('Nothing has been published here yet.')).toBeVisible()

  // A new slug from the admin: the old archive URL is a 301 to the new one.
  await page.goto('/admin/taxonomies/core.category')
  await page.getByRole('button', { name: `Edit ${childName}` }).click()
  await page.getByLabel('Slug').fill(`italia-${stamp}`)
  // Wait for the save itself: the "Edit" button below is on screen throughout,
  // so it doesn't show the PATCH (and its cache write barrier) has finished.
  const saved = page.waitForResponse(
    (r) => r.request().method() === 'PATCH' && r.url().includes('/api/v1/terms/core.category/'),
  )
  await page.getByRole('button', { name: 'Save' }).click()
  expect((await saved).ok()).toBe(true)
  await expect(page.getByRole('button', { name: `Edit ${childName}`, exact: true })).toBeVisible()
  const moved = await request.get(child.path, { maxRedirects: 0 })
  expect(moved.status()).toBe(301)
  expect(moved.headers()['location']).toContain(`/category/italia-${stamp}`)
})
