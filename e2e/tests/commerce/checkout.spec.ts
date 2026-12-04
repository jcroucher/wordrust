// M9 DoD 9.1: a variant product → cart → Stripe checkout → order email. The
// store is set up as an admin would; the shopper uses the storefront's
// plain forms and pays on Stripe's hosted page (the e2e stand-in,
// stripe-standin.ts). The order email is read from the capture mailbox.
// (That the forms work without script is checked over plain HTTP in
// cms-theme's tests/commerce.rs; axe needs script to run here.)
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { adminApi, waitForEmail } from '../helpers/mailbox'
import { setUpStore } from './store'

async function noSeriousViolations(page: Page) {
  const r = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()
  expect(r.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => `${v.id}: ${v.nodes[0]?.target}`)).toEqual([])
}

test('a shopper buys a variant, pays, and gets the confirmation', async ({ browser }) => {
  const started = new Date().toISOString()
  const { productPath } = await setUpStore()
  const shopper = await browser.newContext()
  const page = await shopper.newPage()

  // The product page: choose M (on sale), two of them.
  await page.goto(productPath)
  await expect(page.getByRole('heading', { level: 1, name: 'E2E tee' })).toBeVisible()
  await noSeriousViolations(page)
  await page.getByRole('radio', { name: /^M – 22\.00 AUD/ }).check()
  await page.getByLabel('Quantity').fill('2')
  await page.getByRole('button', { name: 'Add to cart' }).click()

  // The cart: where it's going, then how it's sent.
  await expect(page.getByRole('heading', { level: 1, name: 'Your cart' })).toBeVisible()
  await expect(page.getByRole('rowheader', { name: 'E2E tee – M' })).toBeVisible()
  await page.getByLabel(/^Country/).fill('AU')
  await page.getByLabel('State').fill('QLD')
  await page.getByLabel('Postcode').fill('4000')
  await page.getByRole('button', { name: 'See shipping' }).click()
  await page.getByRole('radio', { name: /Flat rate – 10\.00 AUD/ }).check()
  await page.getByRole('button', { name: 'Choose' }).click()
  // 44.00 + 10.00 shipping, GST 10% on both.
  await expect(page.getByText('59.40 AUD').first()).toBeVisible()
  await noSeriousViolations(page)
  await page.getByRole('link', { name: 'Check out' }).click()

  // The checkout.
  await expect(page.getByRole('heading', { level: 1, name: 'Checkout' })).toBeVisible()
  await page.getByLabel(/^Email/).fill('shopper@e2e.test')
  await page.getByLabel(/^Full name/).fill('Ada Shopper')
  await page.getByLabel(/^Address/).fill('1 Harbour St')
  await page.getByLabel(/^City or suburb/).fill('Brisbane')
  await expect(page.getByRole('radio', { name: /Flat rate.*total 59\.40 AUD/ })).toBeChecked()
  await noSeriousViolations(page)
  await page.getByRole('button', { name: 'Pay' }).click()

  // Stripe's hosted page (the stand-in) for the exact total.
  await expect(page).toHaveURL(new RegExp(`^${process.env.E2E_STRIPE}/pay/`))
  await expect(page.getByRole('heading', { name: 'Pay 59.40 AUD' })).toBeVisible()
  await page.getByRole('button', { name: 'Pay' }).click()

  // Back on the site: paid, and the email is on its way.
  await expect(page.getByRole('heading', { level: 1, name: /^Order \d+$/ })).toBeVisible()
  await expect(page.getByRole('status')).toContainText('your order is paid')
  await expect(page.getByRole('rowheader', { name: 'E2E tee – M' })).toBeVisible()
  await noSeriousViolations(page)
  const api = await adminApi()
  const mail = await waitForEmail(api, 'shopper@e2e.test', 'commerce.order-confirmation', started)
  expect(mail.subject).toMatch(/^Your order \d+ from /)
  expect(mail.body_text).toContain('2 × E2E tee – M')
  expect(mail.body_text).toContain('Total: 59.40 AUD')
  await waitForEmail(api, 'orders@e2e.test', 'commerce.order-notify', started)

  // The admin sees it paid.
  const orders = await (await api.get('/api/v1/commerce/orders?status=paid')).json()
  expect(orders.items.find((o: { email: string }) => o.email === 'shopper@e2e.test').total).toBe(5940)
  await api.dispose()
  await shopper.close()
})
