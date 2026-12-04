// E04-03: the rich-text editor in a real browser. Formatting from the toolbar
// (keyboard and mouse) is saved as Tiptap JSON; reopening and saving again
// without edits round-trips that JSON unchanged; the public page renders the
// same structure the editor showed. (Server/editor HTML parity over the whole
// golden corpus: admin/tests/richtext-parity.test.ts + cms-richtext's
// editor_parity.)
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

async function adminLogin(page: Page) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
}

async function apiLogin(request: APIRequestContext) {
  const res = await request.post('/api/v1/auth/login', { data: { email, password } })
  expect(res.ok()).toBe(true)
}

test('admin/richtext: toolbar formatting saves JSON that round-trips and renders the same', async ({ page, request }) => {
  const stamp = Date.now().toString(36)
  await adminLogin(page)
  await page.goto('/admin/content/core.article/new')
  await page.getByLabel('Title', { exact: true }).fill(`Formatting ${stamp}`)
  const body = page.getByRole('textbox', { name: 'Body', exact: true })
  const toolbar = page.getByRole('toolbar', { name: 'Body' })

  // A heading, from the toolbar with the keyboard (roving tabindex).
  await body.click()
  await page.keyboard.type('Plan your visit')
  await toolbar.getByRole('button', { name: 'Paragraph' }).focus()
  await page.keyboard.press('ArrowRight')
  await expect(toolbar.getByRole('button', { name: 'Heading 2' })).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(toolbar.getByRole('button', { name: 'Heading 2' })).toHaveAttribute('aria-pressed', 'true')

  // A paragraph with bold, italic and inline code.
  await body.press('End')
  await body.press('Enter')
  await page.keyboard.type('Bring ')
  await page.keyboard.press('ControlOrMeta+b')
  await page.keyboard.type('water')
  await page.keyboard.press('ControlOrMeta+b')
  await page.keyboard.type(' and ')
  await toolbar.getByRole('button', { name: 'Italic' }).click()
  await page.keyboard.type('a hat')
  await toolbar.getByRole('button', { name: 'Italic' }).click()
  await page.keyboard.type('.')

  // A bulleted list and a quote.
  await body.press('Enter')
  await toolbar.getByRole('button', { name: 'Bulleted list' }).click()
  await page.keyboard.type('Tickets')
  await body.press('Enter')
  await page.keyboard.type('Maps')
  await body.press('Enter')
  await body.press('Enter')
  await toolbar.getByRole('button', { name: 'Quote' }).click()
  await page.keyboard.type('Worth it.')

  // A link on a word, through the link form.
  await body.press('Enter')
  await body.press('Enter')
  await page.keyboard.type('See the guide')
  await page.keyboard.press('Shift+ArrowLeft')
  await page.keyboard.press('Shift+ArrowLeft')
  await page.keyboard.press('Shift+ArrowLeft')
  await page.keyboard.press('Shift+ArrowLeft')
  await page.keyboard.press('Shift+ArrowLeft')
  await toolbar.getByRole('button', { name: 'Link' }).click()
  await page.getByLabel('Link URL (empty removes the link)').fill('/guide')
  await page.getByRole('button', { name: 'Apply' }).click()

  expect(
    (await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']).analyze()).violations
      .filter((v) => v.impact === 'serious' || v.impact === 'critical')
      .map((v) => v.id),
  ).toEqual([])

  await page.getByRole('button', { name: 'Publish' }).click()
  await expect(page.locator('.alert--success')).toHaveText(/Saved\.|Published\./)
  await expect(page).toHaveURL(/\/admin\/content\/core\.article\/[0-9a-f-]{36}$/)
  const id = page.url().split('/').pop()!

  await apiLogin(request)
  const first = await (await request.get(`/api/v1/objects/core.article/${id}`)).json()
  const types = (first.body.content as { type: string }[]).map((n) => n.type)
  // (Enter twice in a quote leaves an empty paragraph after it, as in Tiptap.)
  expect(types.slice(0, 4)).toEqual(['heading', 'paragraph', 'bulletList', 'blockquote'])
  expect(JSON.stringify(first.body.content.slice(4))).toContain('"href":"/guide"')
  expect(first.body.content[0]).toEqual({ type: 'heading', attrs: { level: 2 }, content: [{ type: 'text', text: 'Plan your visit' }] })
  const marks = (first.body.content[1].content as { marks?: { type: string }[]; text: string }[]).map((t) => [t.text, (t.marks ?? []).map((m) => m.type)])
  expect(marks).toEqual([['Bring ', []], ['water', ['bold']], [' and ', []], ['a hat', ['italic']], ['.', []]])

  // Reload, save without edits: the stored JSON is unchanged.
  await page.reload()
  await expect(body).toContainText('Plan your visit')
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.locator('.alert--success')).toHaveText('Saved.')
  const second = await (await request.get(`/api/v1/objects/core.article/${id}`)).json()
  expect(second.version).toBeGreaterThan(first.version)
  expect(second.body).toEqual(first.body)

  // The public page has the structure the editor showed.
  await page.goto(first.path)
  const prose = page.locator('.prose').first()
  await expect(prose.locator('h2')).toHaveText('Plan your visit')
  await expect(prose.locator('p strong')).toHaveText('water')
  await expect(prose.locator('p em')).toHaveText('a hat')
  await expect(prose.locator('ul li')).toHaveText(['Tickets', 'Maps'])
  await expect(prose.locator('blockquote p')).toHaveText('Worth it.')
  const link = prose.getByRole('link', { name: 'guide' })
  await expect(link).toHaveAttribute('href', '/guide')
  await expect(link).not.toHaveAttribute('target', /.*/)
})
