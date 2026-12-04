// DoD 1.3 (pages) and E04-04, against the real server from global-setup.ts:
// a page built from sections in the admin with the keyboard (add, fill in,
// reorder, publish) renders its three sections in order; a child page lives
// at /parent/child; a template switch changes the layout; a scheduled page is
// published by the scheduler. axe (WCAG 2.2 AA) on the editor and the page.
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

async function apiLogin(request: APIRequestContext): Promise<string> {
  const res = await request.post('/api/v1/auth/login', { data: { email, password } })
  expect(res.ok()).toBe(true)
  return (await res.json()).csrf_token
}

async function create(request: APIRequestContext, csrf: string, body: object) {
  const res = await request.post('/api/v1/objects/core.page', { data: body, headers: { 'X-CSRF-Token': csrf } })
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

async function seriousViolations(page: Page) {
  return (await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']).analyze()).violations
    .filter((v) => v.impact === 'serious' || v.impact === 'critical')
    .map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(' ')).join(', ')}`)
}

test('content/page: a page built from three sections, a child page and a template switch', async ({ page, request }) => {
  const csrf = await apiLogin(request)
  const stamp = Date.now().toString(36)
  const parent = await create(request, csrf, { title: `Visit ${stamp}`, status: 'published' })

  await adminLogin(page)
  await page.goto('/admin/content/core.page/new')
  await expect(page.getByRole('heading', { level: 1, name: 'Add page' })).toBeVisible()
  await page.getByLabel('Title', { exact: true }).fill(`Opening hours ${stamp}`)
  await page.getByLabel('Parent').selectOption({ label: `Visit ${stamp}` })
  const sections = page.getByRole('group', { name: 'Sections' })

  // Add a Hero and fill it in, from the keyboard.
  const add = sections.getByLabel('Add a section')
  await add.focus()
  await add.selectOption({ label: 'Hero' })
  await page.keyboard.press('Tab')
  await expect(sections.getByRole('button', { name: 'Add section' })).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(sections.getByRole('heading', { name: /1\. Hero/ })).toBeFocused()
  await sections.getByLabel('Heading', { exact: true }).fill('Open every day')
  await sections.getByLabel('Introduction').fill('Ten till six & late on Thursdays')

  // A Text section with rich text.
  await add.selectOption({ label: 'Text' })
  await sections.getByRole('button', { name: 'Add section' }).click()
  await sections.getByLabel('Heading (optional)').fill('Getting here')
  const text = sections.getByRole('textbox', { name: 'Text', exact: true })
  await text.click()
  await page.keyboard.type('Take the ferry to the pier.')

  // The Body section, then move it above the Text section.
  await add.selectOption({ label: 'Body' })
  await sections.getByRole('button', { name: 'Add section' }).click()
  // Each action is described by its section's heading.
  const moveUp = page.locator('#f-sections-richtext-body-1-up')
  await expect(moveUp).toHaveAccessibleName('Move up')
  await expect(moveUp).toHaveAccessibleDescription(/3\. Body/)
  await moveUp.focus()
  await page.keyboard.press('Enter')
  await expect(sections.getByRole('heading', { level: 3 })).toHaveText([/1\. Hero/, /2\. Body/, /3\. Text/])
  await expect(moveUp).toBeFocused()
  await expect(moveUp).toHaveAccessibleDescription(/2\. Body/)
  await page.getByRole('textbox', { name: 'Body', exact: true }).click()
  await page.keyboard.type('Free entry for members.')

  expect(await seriousViolations(page)).toEqual([])
  await page.getByRole('button', { name: 'Publish' }).click()
  await expect(page.locator('.alert--success')).toHaveText(/Saved\.|Published\./)
  await expect(page).toHaveURL(/\/admin\/content\/core\.page\/[0-9a-f-]{36}$/)
  const editUrl = page.url()

  // The public page: three sections in order, under the parent's path.
  const path = `/visit-${stamp}/opening-hours-${stamp}`
  await page.goto(path)
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(`Opening hours ${stamp}`)
  // A page's own sections are addressed as page:<id>/<section> (E16a-01).
  const ids = await page.locator('main [data-cms-id^="page:"]').evaluateAll((els) => els.map((e) => e.getAttribute('data-cms-id')!.split('/')[1]))
  expect(ids).toEqual(['hero-1', 'richtext-body-1', 'text-1'])
  await expect(page.getByRole('heading', { level: 2, name: 'Open every day' })).toBeVisible()
  await expect(page.getByText('Ten till six & late on Thursdays')).toBeVisible()
  await expect(page.getByText('Free entry for members.')).toBeVisible()
  await expect(page.locator('[data-cms-id$="/text-1"] .prose p')).toHaveText('Take the ferry to the pier.')
  await expect(page.locator('.entry-header')).not.toHaveClass(/wide/)
  expect(await seriousViolations(page)).toEqual([])

  // A template switch changes the layout around the same sections.
  await page.goto(editUrl)
  await page.getByLabel('Template').selectOption('full-width')
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.locator('.alert--success')).toHaveText('Saved.')
  await page.goto(path)
  await expect(page.locator('.entry-header')).toHaveClass(/wide/)
  await expect(page.locator('main [data-cms-id^="page:"]')).toHaveCount(3)

  // The parent, a rich-text page, still renders its body.
  expect((await request.get(parent.path)).status()).toBe(200)
})

test('content/page: a scheduled page goes live within a minute of its time', async ({ request }) => {
  test.setTimeout(150_000)
  const csrf = await apiLogin(request)
  const stamp = Date.now().toString(36)
  const at = new Date(Date.now() + 5_000).toISOString()
  const scheduled = await create(request, csrf, {
    title: `Later ${stamp}`,
    status: 'scheduled',
    published_at: at,
    sections: [{ id: 'hi', type: 'hero', settings: { heading: `Soon ${stamp}` } }],
  })
  expect((await request.get(scheduled.path)).status()).toBe(404)
  await expect
    .poll(async () => (await (await request.get(`/api/v1/objects/core.page/${scheduled.id}`)).json()).status, { timeout: 75_000, intervals: [2_000] })
    .toBe('published')
  const live = await request.get(scheduled.path)
  expect(live.status()).toBe(200)
  expect(await live.text()).toContain(`Soon ${stamp}`)
})
