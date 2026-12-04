// The e2e store, set up through the admin API as an admin would: open,
// GST, flat shipping in Australia, the stand-in Stripe's keys (after the
// password), and a tee in S and M (M on sale). Idempotent across specs.
import { expect, type APIResponse } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

export async function setUpStore(): Promise<{ productPath: string; variants: Record<string, string> }> {
  const api = await adminApi()
  const ok = async (p: Promise<APIResponse>) => {
    const r = await p
    expect(r.ok(), `${r.status()} ${await r.text()}`).toBe(true)
    return r
  }
  await ok(api.put('/api/v1/commerce/settings', { data: { enabled: true, currency: 'AUD', decimals: 2, prices_include_tax: false, round_at_subtotal: false, notify_email: 'orders@e2e.test' } }))
  const rates = await (await api.get('/api/v1/commerce/tax-rates')).json()
  if (!rates.items.some((r: { name: string }) => r.name === 'GST')) {
    await ok(api.post('/api/v1/commerce/tax-rates', { data: { country: 'AU', rate: '10', name: 'GST' } }))
  }
  const zones = await (await api.get('/api/v1/commerce/shipping-zones')).json()
  if (!zones.items.some((z: { name: string }) => z.name === 'Australia (e2e)')) {
    await ok(api.post('/api/v1/commerce/shipping-zones', {
      data: { name: 'Australia (e2e)', position: 0, locations: [{ code: 'AU', type: 'country' }], methods: [{ id: 'flat_rate:e2e', title: 'Flat rate', kind: 'flat', cost: '10.00' }] },
    }))
  }
  await ok(api.post('/api/v1/auth/step-up', { data: { password: process.env.E2E_PASSWORD } }))
  await ok(api.put('/api/v1/commerce/payments', { data: { secret_key: process.env.E2E_STRIPE_SECRET_KEY, webhook_secret: process.env.E2E_STRIPE_WEBHOOK_SECRET } }))

  const existing = await (await api.get('/api/v1/objects/commerce.product?q=E2E%20tee')).json()
  let product = existing.items.find((p: { title: string }) => p.title === 'E2E tee')
  const variants: Record<string, string> = {}
  if (!product) {
    product = await (await ok(api.post('/api/v1/objects/commerce.product', { data: { title: 'E2E tee', slug: 'e2e-tee', kind: 'variable', status: 'published', options: [{ name: 'Size', values: ['S', 'M'] }] } }))).json()
    for (const [title, sku, price, sale] of [['S', 'E2E-S', 2500, null], ['M', 'E2E-M', 2500, 2200]] as const) {
      const v = await (await ok(api.post('/api/v1/objects/commerce.variant', { data: { title, product: product.id, sku, price, sale_price: sale, option_values: { Size: title }, status: 'published' } }))).json()
      variants[title] = v.id
    }
  } else {
    const list = await (await api.get('/api/v1/objects/commerce.variant?limit=100')).json()
    for (const v of list.items) if (v.title === 'S' || v.title === 'M') variants[v.title] = v.id
  }
  await api.dispose()
  return { productPath: '/product/e2e-tee', variants }
}
