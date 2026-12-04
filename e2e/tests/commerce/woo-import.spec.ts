// M9 DoD 9.3: the WooCommerce import works from both HPOS and legacy order
// storage. Two fixture stores (fixtures/woo-store) hold the same orders in
// each storage; both are checked in the admin, the legacy one's orders are
// compared with WooCommerce's own record of them, then the HPOS one is
// imported and its orders listed with the same totals. A second import of
// the same dump changes nothing.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const fixture = (name: string) => join(process.env.E2E_WOO_STORE!, name)
const cents = (s: string) => Math.round(Number(s) * 100)

async function login(page: Page) {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(process.env.E2E_EMAIL!)
  await page.getByLabel('Password').fill(process.env.E2E_PASSWORD!)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
}

test('both order storages import with matching totals', async ({ page }) => {
  const recorded: { id: number; total: string; status: string }[] = JSON.parse(readFileSync(fixture('orders-legacy.json'), 'utf8'))
  const hposRecorded: typeof recorded = JSON.parse(readFileSync(fixture('orders-hpos.json'), 'utf8'))
  expect(hposRecorded.map((o) => [o.id, o.total])).toEqual(recorded.map((o) => [o.id, o.total]))

  // The legacy dump, checked: every order as WooCommerce recorded it.
  const api = await adminApi()
  const legacy = await (await api.post('/api/v1/commerce/import/woocommerce?dry_run=1', { data: readFileSync(fixture('store-legacy.sql')), headers: { 'Content-Type': 'application/sql' } })).json()
  expect(legacy.storage).toBe('legacy')
  expect(legacy.order_list.map((o: { wp_id: number; total: number }) => [o.wp_id, o.total])).toEqual(recorded.map((o) => [o.id, cents(o.total)]))

  // The HPOS dump, through the admin: checked, then imported.
  await login(page)
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Store settings' }).click()
  await page.getByLabel('Database dump (.sql)').setInputFiles(fixture('store-hpos.sql'))
  await page.getByRole('button', { name: 'Check the dump' }).click()
  await expect(page.getByText('12 orders from HPOS storage')).toBeVisible()
  expect((await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()).violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])
  await page.getByRole('button', { name: 'Import', exact: true }).click()
  await expect(page.getByText(/Imported 6 products \(8 variants\), 12 orders/)).toBeVisible()

  // Every order, at the total WooCommerce recorded.
  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Orders' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Orders' })).toBeVisible()
  const orders = (await (await api.get('/api/v1/commerce/orders?limit=200')).json()).items.filter((o: { source: string }) => o.source === 'import:woocommerce')
  const byOrigin = new Map(orders.map((o: { origin: string; total: number }) => [o.origin, o.total]))
  for (const o of hposRecorded) expect(byOrigin.get(`woocommerce:${o.id}`), `order ${o.id}`).toBe(cents(o.total))
  await expect(page.getByRole('cell', { name: 'Imported' }).first()).toBeVisible()

  // Again: nothing new.
  const again = await (await api.post('/api/v1/commerce/import/woocommerce', { data: readFileSync(fixture('store-hpos.sql')), headers: { 'Content-Type': 'application/sql' } })).json()
  expect([again.orders, again.products, again.variants]).toEqual([0, 0, 0])
  await api.dispose()
})
