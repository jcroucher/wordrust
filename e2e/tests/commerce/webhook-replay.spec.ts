// M9 DoD 9.2: webhook replay is idempotent. An order is paid on the stand-in
// Stripe; then every event it sent is delivered again, twice, in shuffled
// order, along with a duplicate of the payment under a new event id. The
// order, its events and the email outbox end as they were after the single
// in-order delivery. A forged event is refused.
import { expect, test } from '@playwright/test'
import { sign } from '../../stripe-standin'
import { adminApi, waitForEmail } from '../helpers/mailbox'
import { setUpStore } from './store'

test('replayed and shuffled webhooks change nothing', async ({ browser, request }) => {
  const started = new Date().toISOString()
  const { variants } = await setUpStore()
  const shopper = await browser.newContext()
  const page = await shopper.newPage()
  // Straight to the cart with S, then the checkout, then pay.
  const add = await page.request.post('/cart/add', { form: { variant: variants.S!, qty: '1' }, maxRedirects: 0 })
  expect(add.status()).toBe(303)
  await page.goto('/checkout')
  for (const [label, value] of [[/^Email/, 'replay@e2e.test'], [/^Full name/, 'Re Play'], [/^Address/, '2 Bay Rd'], [/^City or suburb/, 'Brisbane'], [/^Country/, 'AU']] as const) {
    await page.getByLabel(label).fill(value)
  }
  await page.getByRole('button', { name: /Pay|Continue/ }).click()
  // No shipping chosen yet: the options come back for the address.
  if (!page.url().includes('/pay/')) {
    await page.getByRole('radio', { name: /Flat rate/ }).check()
    await page.getByRole('button', { name: 'Pay' }).click()
  }
  await expect(page).toHaveURL(/\/pay\//)
  await page.getByRole('button', { name: 'Pay' }).click()
  await expect(page.getByRole('status')).toContainText('your order is paid')
  const api = await adminApi()
  await waitForEmail(api, 'replay@e2e.test', 'commerce.order-confirmation', started)

  const order = (await (await api.get('/api/v1/commerce/orders')).json()).items.find((o: { email: string }) => o.email === 'replay@e2e.test')
  const snapshot = async () => {
    const o = await (await api.get(`/api/v1/commerce/orders/${order.id}`)).json()
    const mails = (await (await api.get('/api/v1/dev/emails')).json()).items.filter((e: { to_addr: string }) => e.to_addr === 'replay@e2e.test')
    return { status: o.status, total: o.total, events: o.events.map((e: { kind: string }) => e.kind), mails: mails.map((m: { template: string }) => m.template).sort() }
  }
  // Let the worker settle, then take the state after one in-order delivery.
  await expect.poll(async () => (await snapshot()).status, { timeout: 15_000 }).toBe('paid')
  const once = await snapshot()
  expect(once.mails).toEqual(['commerce.order-confirmation'])

  // Every event, twice, shuffled; and the payment again under a new id.
  const sent: { id: string; payload: string }[] = await (await request.get(`${process.env.E2E_STRIPE}/_events`)).json()
  const mine = sent.filter((e) => e.payload.includes(order.id))
  expect(mine.length).toBe(1)
  const again = mine[0]!.payload.replace(mine[0]!.id, `${mine[0]!.id}_async`).replace('checkout.session.completed', 'checkout.session.async_payment_succeeded')
  const deliveries = [...mine.map((e) => e.payload), ...mine.map((e) => e.payload), again].sort(() => Math.random() - 0.5)
  for (const payload of deliveries) {
    const res = await request.post('/commerce/webhooks/stripe', { headers: { 'Stripe-Signature': sign(payload), 'Content-Type': 'application/json' }, data: payload })
    expect(res.status()).toBe(200)
  }
  // A forged one: refused, nothing stored.
  const forged = mine[0]!.payload.replace(/"amount_total":\d+/, '"amount_total":1')
  const bad = await request.post('/commerce/webhooks/stripe', { headers: { 'Stripe-Signature': sign(mine[0]!.payload), 'Content-Type': 'application/json' }, data: forged })
  expect(bad.status()).toBe(400)

  // Give the worker time to (not) do anything, then compare.
  await new Promise((r) => setTimeout(r, 3_000))
  expect(await snapshot()).toEqual(once)
  await api.dispose()
  await shopper.close()
})
