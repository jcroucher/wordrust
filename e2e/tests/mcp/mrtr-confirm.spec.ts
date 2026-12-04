// M4 DoD 4.3: destructive tools require confirmation. 2026-07-28 (MRTR): a
// publish answers `input_required`; declining leaves the post a draft, and
// accepting with the echoed `requestState` publishes it, once. A 2025-11-25
// client that can't elicit is refused and nothing changes.
import { expect, test } from '@playwright/test'
import { pat, Session, stateless } from '../helpers/mcp'

const accept = { confirm: { action: 'accept', content: {} } }
const decline = { confirm: { action: 'decline' } }

test('publishing over MCP waits for the user to confirm', async ({ baseURL, page }) => {
  const token = pat(['content:read', 'content:write', 'content:publish'])
  const call = (args: Record<string, unknown>, extra: Record<string, unknown> = {}) =>
    stateless(baseURL!, token, 'tools/call', { name: 'core_article_publish', arguments: args, ...extra })

  const created = await stateless(baseURL!, token, 'tools/call', { name: 'core_article_create', arguments: { title: 'Confirm me' } })
  expect(created.status, JSON.stringify(created.body)).toBe(200)
  const post = created.body.result.structuredContent
  const status = async () => (await stateless(baseURL!, token, 'tools/call', { name: 'core_article_get', arguments: { id: post.id } })).body.result.structuredContent.status

  // Asked, declined: still a draft.
  let r = await call({ id: post.id })
  expect(r.body.result.resultType).toBe('input_required')
  expect(Object.keys(r.body.result.inputRequests)).toEqual(['confirm'])
  r = await call({ id: post.id }, { inputResponses: decline, requestState: r.body.result.requestState })
  expect(r.body.result.structuredContent.error.code).toBe('confirmation_declined')
  expect(await status()).toBe('draft')

  // Asked, accepted: published. The same answer can't be replayed.
  r = await call({ id: post.id })
  const state = r.body.result.requestState
  r = await call({ id: post.id }, { inputResponses: accept, requestState: state })
  expect(r.body.result.isError ?? false, JSON.stringify(r.body)).toBe(false)
  expect(await status()).toBe('published')
  r = await call({ id: post.id }, { inputResponses: accept, requestState: state })
  expect(r.body.result.structuredContent.error.code).toBe('confirmation_invalid')
  const live = (await stateless(baseURL!, token, 'tools/call', { name: 'core_article_get', arguments: { id: post.id } })).body.result.structuredContent
  await page.goto(live.path)
  await expect(page.getByRole('heading', { name: 'Confirm me' })).toBeVisible()

  // A client without elicitation gets confirmation_required.
  const other = (await stateless(baseURL!, token, 'tools/call', { name: 'core_article_create', arguments: { title: 'Never asked' } })).body.result.structuredContent
  const s = await Session.open(baseURL!, token, null)
  const refused = await s.call('core_article_publish', { id: other.id })
  expect(refused.error.code).toBe('confirmation_required')
  expect(s.asked).toBe(0)
  await s.close()
  expect((await stateless(baseURL!, token, 'tools/call', { name: 'core_article_get', arguments: { id: other.id } })).body.result.structuredContent.status).toBe('draft')
})
