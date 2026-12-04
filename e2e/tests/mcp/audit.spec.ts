// M4 DoD 4.4: every MCP call is in the audit log. Calls in both protocol
// versions (a read, a write, a refused scope, an unknown tool, a confirmed
// publish), then the admin's "Recent MCP activity" lists each with its
// outcome, and the log holds no argument values.
import { expect, test } from '@playwright/test'
import { pat, Session, stateless } from '../helpers/mcp'

const email = process.env.E2E_EMAIL!
const password = process.env.E2E_PASSWORD!

test('every MCP call is audited and shown to admins', async ({ baseURL, page }) => {
  const token = pat(['content:read', 'content:write', 'content:publish'])
  const reader = pat(['content:read'])
  const secret = `Audit secret ${Date.now()}`

  const s = await Session.open(baseURL!, token)
  const post = await s.call('core_article_create', { title: secret })
  await s.call('core_article_publish', { id: post.id })
  const unknown = await s.request('tools/call', { name: 'releases_approve', arguments: {} })
  expect(unknown.error).toBeTruthy()
  await s.close()
  const listed = await stateless(baseURL!, reader, 'tools/call', { name: 'core_article_list', arguments: { limit: 1 } })
  expect(listed.status).toBe(200)
  const refused = await stateless(baseURL!, reader, 'tools/call', { name: 'core_article_create', arguments: { title: 'x' } })
  expect(refused.status).toBe(403)

  await page.goto('/admin/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Dashboard' })).toBeVisible()
  await page.goto('/admin/tokens')
  const activity = page.locator('table', { has: page.getByRole('columnheader', { name: 'Tool' }) })
  for (const [tool, outcome] of [
    ['core_article_create', 'ok'],
    ['core_article_publish', 'ok'],
    ['releases_approve', 'unknown_tool'],
    ['core_article_list', 'ok'],
    ['core_article_create', 'insufficient_scope'],
  ]) {
    await expect(activity.getByRole('row').filter({ hasText: tool }).filter({ hasText: outcome }).first()).toBeVisible()
  }

  // No argument values in the log: the API returns the rows as stored.
  const rows = await page.request.get('/api/v1/mcp/calls?limit=50')
  expect(rows.ok()).toBe(true)
  const text = await rows.text()
  expect(text).toContain('args_sha256')
  expect(text).not.toContain(secret)
  expect(text).not.toContain(token)
})
