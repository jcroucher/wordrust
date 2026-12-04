// E16d: the store screens. Orders (mark sent, refund behind the password),
// store settings (payment keys never shown back; zone locations typed),
// coupons and stock.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import axe from 'axe-core'
import OrdersView from '../src/views/OrdersView.vue'
import StoreSettingsView from '../src/views/StoreSettingsView.vue'
import CouponsView from '../src/views/CouponsView.vue'
import { store } from '../src/store'
import { money, type Order } from '../src/api'
import { mockFetch, testRouter } from './helpers'

const SETTINGS = { enabled: true, currency: 'AUD', decimals: 2, prices_include_tax: false, round_at_subtotal: false, notify_email: null }

const ORDER: Order = {
  id: 'o1',
  number: 1001,
  status: 'paid',
  currency: 'AUD',
  email: 'ada@example.org',
  customer_id: 'c1',
  billing_address: null,
  shipping_address: { name: 'Ada', line1: '1 Harbour St', line2: '', city: 'Brisbane', state: 'QLD', postcode: '4000', country: 'AU', phone: '' },
  lines: [{ variant: 'v1', sku: 'TEE-M', title: 'Harbour tee – M', qty: 2, unit_price: 2200, subtotal: 4400, total: 4400, tax: 440 }],
  shipping_lines: [{ method: 'flat_rate:1', title: 'Flat rate', cost: 1000, tax: 100 }],
  tax_lines: [{ rate_id: 1, label: 'GST', amount: 540 }],
  discount_lines: [],
  subtotal: 4400,
  discount_total: 0,
  shipping_total: 1000,
  tax_total: 540,
  total: 5940,
  refunded_total: 0,
  payment_provider: 'stripe',
  payment_ref: 'cs_test_1',
  source: 'checkout',
  origin: null,
  note: '<b>leave at the door</b>',
  created_at: '2026-10-27T01:00:00Z',
  paid_at: '2026-10-27T01:02:00Z',
  events: [{ kind: 'created', data: {}, actor: null, at: '2026-10-27T01:00:00Z' }],
}

async function noSeriousViolations(el: Element) {
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  expect(res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
}

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('money', () => {
  it('formats minor units without floats', () => {
    expect(money(5940)).toBe('59.40')
    expect(money(5)).toBe('0.05')
    expect(money(-250)).toBe('-2.50')
    expect(money(1200, 0)).toBe('1200')
  })
})

describe('orders', () => {
  it('shows an order, marks it sent, and refunds only after the password', async () => {
    const router = testRouter()
    await router.push('/store/orders/o1')
    const { calls } = mockFetch({
      'GET /commerce/settings': { body: SETTINGS },
      'GET /commerce/orders': { body: { items: [ORDER], next: null } },
      'GET /commerce/orders/o1': { body: ORDER },
      'POST /commerce/orders/o1/fulfil': { body: { ...ORDER, status: 'fulfilled' } },
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /commerce/orders/o1/refund': { body: { ...ORDER, status: 'partially_refunded', refunded_total: 500 } },
    })
    const w = mount(OrdersView, { props: { id: 'o1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.get('#ord-title').text()).toContain('Order 1001')
    expect(w.text()).toContain('59.40 AUD')
    expect(w.text()).toContain('GST 5.40')
    // The shopper's note is text, never markup.
    expect(w.find('dd b').exists()).toBe(false)
    await noSeriousViolations(w.element.parentElement!)

    await w.get('#ord-tracking').setValue('AP123')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.url.endsWith('/fulfil'))!.body).toEqual({ tracking: 'AP123' })

    // Refunds: the password field shows, and the step-up comes first.
    await w.get('#ord-amount').setValue('5.00')
    await w.get('#ord-password').setValue('hunter2')
    await w.get('form[aria-labelledby="ord-refund"]').trigger('submit')
    await flushPromises()
    const order = calls.map((c) => `${c.method} ${c.url.replace('/api/v1', '')}`)
    const stepUp = order.indexOf('POST /auth/step-up')
    expect(stepUp).toBeGreaterThan(-1)
    expect(order.indexOf('POST /commerce/orders/o1/refund')).toBeGreaterThan(stepUp)
    expect(calls.find((c) => c.url.endsWith('/refund'))!.body).toEqual({ amount: '5.00', reason: '' })
  })

  it('offers no refund to editors', async () => {
    store.user = { id: 'u2', email: 'e@example.com', display_name: 'E', role: 'editor' }
    const router = testRouter()
    await router.push('/store/orders/o1')
    mockFetch({
      'GET /commerce/settings': { body: SETTINGS },
      'GET /commerce/orders': { body: { items: [ORDER], next: null } },
      'GET /commerce/orders/o1': { body: ORDER },
    })
    const w = mount(OrdersView, { props: { id: 'o1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('#ord-amount').exists()).toBe(false)
    expect(w.find('#ord-tracking').exists()).toBe(true)
  })
})

describe('store settings', () => {
  it('never shows payment keys back, and sends only what was typed', async () => {
    const { calls } = mockFetch({
      'GET /commerce/settings': { body: SETTINGS },
      'GET /commerce/payments': { body: { provider: 'stripe', secret_key_set: true, webhook_secret_set: false, webhook_url: 'https://shop.example/commerce/webhooks/stripe', events: ['checkout.session.completed'] } },
      'GET /commerce/tax-rates': { body: { items: [] } },
      'GET /commerce/shipping-zones': { body: { items: [] } },
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'PUT /commerce/payments': { body: { provider: 'stripe', secret_key_set: true, webhook_secret_set: true, webhook_url: 'x', events: [] } },
      'POST /commerce/shipping-zones': { status: 201, body: { id: 1, name: 'AU', position: 1, locations: [], methods: [] } },
    })
    const w = mount(StoreSettingsView, { global: { plugins: [testRouter()] }, attachTo: document.body })
    await flushPromises()
    expect((w.get('#st-sk').element as HTMLInputElement).value).toBe('')
    expect(w.get('#st-sk-hint').text()).toContain('Set.')
    expect(w.text()).toContain('https://shop.example/commerce/webhooks/stripe')
    await noSeriousViolations(w.element.parentElement!)

    await w.get('#st-wh').setValue('whsec_abc')
    await w.get('#st-password').setValue('hunter2')
    await w.get('form[aria-labelledby="st-pay"]').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'PUT' && c.url.endsWith('/commerce/payments'))!.body).toEqual({ webhook_secret: 'whsec_abc' })
    expect((w.get('#st-wh').element as HTMLInputElement).value).toBe('')

    // A zone's locations: countries, states and postcodes, by their shape.
    const add = w.findAll('button').find((b) => b.text() === 'Add a zone')!
    await add.trigger('click')
    await w.get('#sz-name').setValue('Brisbane')
    await w.get('#sz-locations').setValue('AU\nUS:CA\n40*, 4000...4099')
    await w.get('#sz-m0-cost').setValue('10.00')
    await w.get('form[aria-label="Shipping zone"]').trigger('submit')
    await flushPromises()
    const zone = calls.find((c) => c.method === 'POST' && c.url.endsWith('/shipping-zones'))!.body as { locations: unknown; methods: unknown }
    expect(zone.locations).toEqual([
      { code: 'AU', type: 'country' },
      { code: 'US:CA', type: 'state' },
      { code: '40*', type: 'postcode' },
      { code: '4000...4099', type: 'postcode' },
    ])
    expect(zone.methods).toEqual([{ id: undefined, title: 'Flat rate', kind: 'flat', cost: '10.00', taxable: true }])
  })
})

describe('coupons and stock', () => {
  it('creates a coupon, and sets or stops tracking stock', async () => {
    const { calls } = mockFetch({
      'GET /commerce/coupons': { body: { items: [{ code: 'ten', kind: 'percent', amount: '10.0000', free_shipping: false, exclude_sale_items: false, individual_use: false, enabled: true, usage_count: 3 }] } },
      'POST /commerce/coupons': { status: 201, body: { code: 'cart5', kind: 'fixed_cart', amount: '5.00', free_shipping: false, exclude_sale_items: false, individual_use: false, enabled: true, usage_count: 0 } },
      'GET /objects/commerce.variant': { body: { items: [{ id: 'v1', title: 'Harbour tee – S', status: 'published' }], next_cursor: null } },
      'GET /commerce/inventory/v1': { body: { tracked: true, stock: { variant: 'v1', on_hand: 4, reserved: 1, policy: 'deny', low_stock: null }, available: 3 } },
      'PUT /commerce/inventory/v1': (c) => ({ body: { tracked: !('tracked' in (c.body as object)), stock: null } }),
    })
    const w = mount(CouponsView, { attachTo: document.body })
    await flushPromises()
    expect(w.text()).toContain('10% off')
    expect(w.text()).toContain('Switch off')
    expect((w.get('#stk-v1').element as HTMLInputElement).value).toBe('4')
    await noSeriousViolations(w.element.parentElement!)

    await w.get('button.btn--primary').trigger('click')
    await w.get('#cp-code').setValue('cart5')
    await w.get('#cp-kind').setValue('fixed_cart')
    await w.get('#cp-amount').setValue('5.00')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toMatchObject({ code: 'cart5', kind: 'fixed_cart', amount: '5.00', enabled: true })

    const save = w.findAll('button').find((b) => b.text().startsWith('Save') && b.text().includes('stock'))!
    await w.get('#stk-v1').setValue('7')
    await save.trigger('click')
    await flushPromises()
    expect(calls.filter((c) => c.method === 'PUT').at(-1)!.body).toEqual({ on_hand: 7, policy: 'deny', low_stock: null })
    await w.get('#stk-v1').setValue('')
    await save.trigger('click')
    await flushPromises()
    expect(calls.filter((c) => c.method === 'PUT').at(-1)!.body).toEqual({ tracked: false })
  })
})

describe('woocommerce import', () => {
  it('checks a dump first, then imports it, and lists what came over differently', async () => {
    const found = { dry_run: true, storage: 'legacy', products: 6, variants: 8, orders: 12, customers: 3, coupons: 6, tax_rates: 5, zones: 3, items: [{ plugin: 'woocommerce', source: 'coupon vip', status: 'reported', detail: 'imported switched off' }] }
    const { calls } = mockFetch({
      'GET /commerce/settings': { body: SETTINGS },
      'GET /commerce/payments': { body: { provider: 'stripe', secret_key_set: false, webhook_secret_set: false, webhook_url: 'x', events: [] } },
      'GET /commerce/tax-rates': { body: { items: [] } },
      'GET /commerce/shipping-zones': { body: { items: [] } },
      'POST /commerce/import/woocommerce': (c) => ({ body: c.url.includes('dry_run=1') ? found : { ...found, dry_run: undefined, unchanged: 0 } }),
    })
    const w = mount(StoreSettingsView, { global: { plugins: [testRouter()] }, attachTo: document.body })
    await flushPromises()
    const input = w.get('#st-dump')
    Object.defineProperty(input.element, 'files', { value: [new File(['-- dump'], 'site.sql', { type: 'application/sql' })] })
    await input.trigger('change')
    await w.findAll('button').find((b) => b.text() === 'Check the dump')!.trigger('click')
    await flushPromises()
    expect(w.text()).toContain('12 orders from legacy post storage')
    expect(w.text()).toContain('coupon vip: imported switched off')
    expect(calls.filter((c) => c.url.includes('/import/')).every((c) => c.headers['Content-Type'] === 'application/sql')).toBe(true)
    await w.findAll('button').find((b) => b.text() === 'Import')!.trigger('click')
    await flushPromises()
    expect(calls.filter((c) => c.url.includes('/import/')).map((c) => c.url.includes('dry_run'))).toEqual([true, false])
    expect(w.text()).toContain('Imported 6 products (8 variants), 12 orders')
  })
})
