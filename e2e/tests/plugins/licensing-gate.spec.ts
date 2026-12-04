// M8 DoD 8.4 (E16c-08): the licensing gate blocks a proprietary plugin from
// being converted from its source unless spec-only mode is chosen. The
// plugin is scanned without running it; the decision needs the admin's
// attestation and is audited.
import { execFileSync } from 'node:child_process'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import AxeBuilder from '@axe-core/playwright'
import { expect, test } from '@playwright/test'
import { adminApi } from '../helpers/mailbox'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

function psql(sql: string): string {
  return execFileSync('psql', [process.env.E2E_DATABASE_URL!, '-Atc', sql], { encoding: 'utf8' }).trim()
}

/** The fixture plugin `name`, zipped in its folder as WordPress ships plugins. */
function pluginZip(name: string): string {
  const out = join(mkdtempSync(join(tmpdir(), 'plugin-')), `${name}.zip`)
  execFileSync('zip', ['-qr', out, name], { cwd: process.env.E2E_PLUGIN_FIXTURES! })
  return out
}

test.afterAll(() => {
  psql('DELETE FROM plugin_conversions')
})

test('a proprietary plugin converts only spec-only', async ({ page }) => {
  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()

  await page.getByRole('navigation', { name: 'Admin' }).getByRole('link', { name: 'Plugins' }).click()
  await page.getByLabel('Plugin (.zip)').setInputFiles(pluginZip('pro-widgets'))
  await page.getByRole('button', { name: 'Upload and scan' }).click()
  const plugin = page.getByRole('region', { name: /Pro Widgets/ })
  await expect(plugin.getByRole('heading', { name: 'Licence: Proprietary' })).toBeVisible()
  await expect(plugin.getByText('licence evidence conflicts')).toBeVisible()
  await expect(plugin.getByText(/Licence-key or update code/)).toContainText('plugins_api')
  expect((await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze()).violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)).toEqual([])

  // From its source: blocked in the screen, and by the server however asked.
  await expect(plugin.getByLabel(/From its source/)).toBeDisabled()
  const id = psql("SELECT id FROM plugin_conversions WHERE name = 'Pro Widgets'")
  const api = await adminApi()
  const res = await api.post(`/api/v1/plugin-conversions/${id}/decision`, { data: { mode: 'source-informed', attest: true } })
  expect(res.status()).toBe(403)
  expect((await res.json()).error.code).toBe('licence_blocks_source')
  await api.dispose()

  // Spec-only, attested: recorded and audited.
  await plugin.getByLabel(/Spec-only/).check()
  await plugin.getByRole('button', { name: 'Record the decision' }).click()
  await expect(plugin.getByText('Confirm you may modify this plugin')).toBeVisible()
  await plugin.getByLabel(/obtained this copy of the plugin legitimately/).check()
  await plugin.getByRole('button', { name: 'Record the decision' }).click()
  await expect(plugin.getByText(/Recorded: spec-only, module licence Apache-2.0/)).toBeVisible()
  expect(psql("SELECT details->>'mode' FROM audit_log WHERE action = 'plugin.licence_decision' ORDER BY id DESC LIMIT 1")).toBe('spec-only')

  // A GPL plugin may convert from its source.
  await page.getByLabel('Plugin (.zip)').setInputFiles(pluginZip('gpl-toc'))
  await page.getByRole('button', { name: 'Upload and scan' }).click()
  const toc = page.getByRole('region', { name: /Table of Contents Example/ })
  await expect(toc.getByLabel(/From its source/)).toBeEnabled()
  await toc.getByLabel(/obtained this copy of the plugin legitimately/).check()
  await toc.getByRole('button', { name: 'Record the decision' }).click()
  await expect(toc.getByText(/Recorded: source-informed, module licence GPL-2.0-or-later/)).toBeVisible()
})
