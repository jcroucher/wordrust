// M4 DoD 4.2: a 2025-11-25 client works. The `initialize` lifecycle and its
// `Mcp-Session-Id`, against the real server: list the tools, then write and
// publish a post (confirming the publish on the session) and see it on the
// site. Deploy, approve and user tools never appear.
import { expect, test } from '@playwright/test'
import { pat, Session } from '../helpers/mcp'

test('a 2025-11-25 client lists tools, creates and publishes a post', async ({ baseURL, page }) => {
  const token = pat(['content:read', 'content:write', 'content:publish'])
  const s = await Session.open(baseURL!, token)
  const tools = await s.tools()
  expect(tools).toEqual(expect.arrayContaining(['core_article_list', 'core_article_create', 'core_article_publish']))
  for (const t of tools) expect(t).not.toMatch(/(^|_)(deploy|approve|release|rollback|users?|token)(_|$)/)

  const post = await s.call('core_article_create', { title: 'Hello from a 2025-11-25 client' })
  expect(post.status).toBe('draft')
  const live = await s.call('core_article_publish', { id: post.id })
  expect(live.status, JSON.stringify(live)).toBe('published')
  expect(s.asked).toBe(1)
  await s.close()

  await page.goto(live.path)
  await expect(page.getByRole('heading', { name: 'Hello from a 2025-11-25 client' })).toBeVisible()
})
