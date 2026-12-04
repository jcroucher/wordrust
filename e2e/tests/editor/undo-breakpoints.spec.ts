// DoD 6.2 (E16a-05 to E16a-07): the visual editor's breakpoints and undo/redo
// in a real browser. A style set at a breakpoint applies from that width up
// and not below it; undo and redo restore the canvas and the saved draft; a
// token change updates the canvas without reloading it; the editor (and the
// page in its canvas) has no serious axe issues. Keyboard only where it
// matters: the Layers tree selects without the mouse.
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Frame, type Page } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

async function login(page: Page) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
}

function canvas(page: Page): Frame {
  const f = page.frames().find((fr) => fr.url().includes('/_cms/editor/preview/'))
  if (!f) throw new Error('no canvas frame')
  return f
}

/** A computed style of the post list in the canvas. */
async function postsStyle(page: Page, prop: string): Promise<string> {
  return canvas(page).evaluate(
    (p) => getComputedStyle(document.querySelector('[data-cms-id="home/posts"]')!).getPropertyValue(p),
    prop,
  )
}

async function saved(page: Page) {
  await expect(page.locator('.design__status')).toHaveText(/Draft saved|No changes/)
}

test.afterAll(async () => {
  // Leave no draft behind for the other specs.
  const api = await adminApi()
  await api.delete('/api/v1/editor/draft')
  await api.dispose()
})

test('breakpoints, undo and redo, and live tokens', async ({ page }) => {
  await login(page)
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Design' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Design' })).toBeVisible()
  await expect(page.locator('iframe.design__frame')).toBeVisible()
  await expect.poll(() => page.frames().some((f) => f.url().includes('/_cms/editor/preview/home'))).toBe(true)

  // Select the post list from the keyboard: the inspector takes focus.
  await page.getByRole('treeitem', { name: /Site header/ }).focus()
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('Enter')
  const inspector = page.getByRole('heading', { level: 2, name: 'Post list' })
  await expect(inspector).toBeFocused()
  await expect(page.locator('.design__outline')).toBeVisible()

  // Centre it from tablet width up.
  await page.getByRole('radio', { name: /Tablet/ }).check()
  await page.getByRole('tab', { name: 'Style' }).click()
  await page.getByLabel('Alignment').selectOption('center')
  await saved(page)
  await expect.poll(() => postsStyle(page, 'text-align')).toBe('center')
  // Bigger text on desktop only.
  await page.getByRole('radio', { name: /Desktop/ }).check()
  await page.getByLabel('Text size').fill('2rem')
  await page.getByLabel('Text size').press('Enter')
  await saved(page)
  await expect.poll(() => postsStyle(page, 'font-size')).toBe('32px')
  await expect.poll(() => postsStyle(page, 'text-align')).toBe('center')

  await page.getByRole('radio', { name: /Tablet/ }).check()
  await expect.poll(() => postsStyle(page, 'text-align')).toBe('center')
  await expect.poll(() => postsStyle(page, 'font-size')).not.toBe('32px')
  await page.getByRole('radio', { name: /Mobile/ }).check()
  await expect.poll(() => postsStyle(page, 'text-align')).not.toBe('center')
  await expect.poll(() => postsStyle(page, 'font-size')).not.toBe('32px')

  // Undo both, then redo both: the canvas and the saved draft follow.
  const api = await adminApi()
  const overrides = async () => {
    const doc = await (await api.get('/api/v1/editor')).json()
    const file = doc.draft?.files?.['overrides.json']
    return file ? JSON.parse(file).overrides : {}
  }
  await page.getByRole('radio', { name: /Desktop/ }).check()
  const undo = page.getByRole('button', { name: 'Undo' })
  const redo = page.getByRole('button', { name: 'Redo' })
  await undo.click()
  await saved(page)
  await expect.poll(() => postsStyle(page, 'font-size')).not.toBe('32px')
  await undo.click()
  await saved(page)
  await expect.poll(() => postsStyle(page, 'text-align')).not.toBe('center')
  await expect.poll(overrides).toEqual({})
  await redo.click()
  await redo.click()
  await saved(page)
  await expect.poll(() => postsStyle(page, 'font-size')).toBe('32px')
  // (The live theme may already style the post list: only these two are the draft's.)
  await expect.poll(overrides).toMatchObject({ 'home/posts': { md: { 'text-align': 'center' }, lg: { 'font-size': '2rem' } } })
  await api.dispose()

  // A token change restyles the canvas without reloading it.
  await canvas(page).evaluate(() => ((window as unknown as { __kept: number }).__kept = 1))
  await page.getByRole('button', { name: /Tokens/ }).click()
  const accent = page.locator('#token-color-light-accent')
  await accent.fill('#7a1fa2')
  await accent.press('Enter')
  await saved(page)
  await expect
    .poll(() => canvas(page).evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--color-accent').trim()))
    .toBe('#7a1fa2')
  expect(await canvas(page).evaluate(() => (window as unknown as { __kept?: number }).__kept)).toBe(1)

  const { violations } = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(' ')).join(', ')}`)).toEqual([])
})
