import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import MigrationView from '../src/views/MigrationView.vue'
import type { Migration } from '../src/api'
import { DEFAULT_TYPES, store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

function migration(): Migration {
  return {
    id: 'm1',
    source: 'site.xml',
    site_url: 'https://old.test',
    created_at: '2026-10-20T00:00:00Z',
    updated_at: '2026-10-20T00:00:00Z',
    inventory: {
      source: { kind: 'wxr', title: 'Old Site', site_url: 'https://old.test', wxr_version: '1.2', wordpress_version: '7.1.3', language: 'en-US' },
      post_types: {
        post: { total: 3, by_status: { publish: 2, draft: 1 }, hierarchical: false, builtin: true },
        event: { total: 4, by_status: { publish: 4 }, hierarchical: false, builtin: false },
      },
      taxonomies: { category: { terms: 2, hierarchical: true, builtin: true, assignments: 3, used_by: { post: 3 }, term_meta_keys: [] } },
      fields: {
        post: {
          custom_rating: { rows: 1, items: 1, distinct: 1, distinct_capped: false, kind: 'int', multiple: false, owner: null, internal: false, sample: '5' },
          _thumbnail_id: { rows: 1, items: 1, distinct: 1, distinct_capped: false, kind: 'id-ref', multiple: false, owner: 'WordPress', internal: false, sample: null },
        },
      },
      authors: 2,
      comments: { total: 1, by_status: { '1': 1 } },
      media: { attachments: 5, by_extension: { jpg: 5 }, scaled: 1, offloaded: 0 },
      blocks: {
        'core/paragraph': { uses: 9, items: 2, support: 'converted', empty_saved_html: 0 },
        'acme/pricing-table': { uses: 1, items: 1, support: 'unsupported', empty_saved_html: 0 },
      },
      classic_items: 1,
      shortcodes: { 'contact-form-7': { uses: 1, items: 1, support: 'unsupported', owner: 'Contact Form 7' } },
      plugins: { 'Contact Form 7': { evidence: ['shortcode [contact-form-7]'], handling: 'reported' } },
      features: { menus: 1, menu_items: 3, sticky_posts: 0, password_protected: 0, reusable_blocks: 0 },
      data_quality: { zero_gmt_dates: [], mojibake: [], broken_serialized: [], refused_objects: [{ wp_id: 9, key: '_x', detail: 'PHP object `O:Acme`' }] },
    },
    plan: {
      version: 1,
      types: [
        { from: 'event', action: 'skip', origin: 'default', reason: 'No content type here matches it.', affected: 4, needs_review: true },
        { from: 'post', action: 'import', to: 'core.article', origin: 'default', affected: 3 },
      ],
      taxonomies: [{ from: 'category', action: 'import', to: 'core.category', origin: 'default', affected: 2 }],
      fields: [
        { post_type: 'post', from: '_thumbnail_id', action: 'importer', to: 'featured_image', kind: 'id-ref', origin: 'default', reason: 'Mapped by the importer.', affected: 1 },
        { post_type: 'post', from: 'custom_rating', action: 'ext', to: 'custom_rating', kind: 'int', origin: 'default', affected: 1 },
      ],
    },
    errors: [],
    dry_run: null,
    targets: {
      types: [{ id: 'core.article', label: 'Post' }, { id: 'core.page', label: 'Page' }],
      taxonomies: [{ id: 'core.category', label: 'Category' }],
      fields: { 'core.article': [], 'core.page': [] },
    },
  }
}

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'A', role: 'admin' }
  store.checked = true
  store.types = DEFAULT_TYPES
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

async function open(step: 'inventory' | 'mapping' | 'dry-run' | 'report' | 'cutover', routes: Parameters<typeof mockFetch>[0] = {}) {
  const mock = mockFetch({ 'GET /migrations/m1': { body: migration() }, ...routes })
  return mountAt(step, mock)
}

async function mountAt(step: string, mock: ReturnType<typeof mockFetch>) {
  const router = testRouter()
  await router.push(`/migrate/m1?step=${step}`)
  const w = mount(MigrationView, { props: { id: 'm1' }, global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, ...mock }
}

async function serious(el: Element) {
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
}

describe('migration wizard', () => {
  it('inventory: counts first, then what will not come over', async () => {
    const { w } = await open('inventory')
    const counts = w.find('dl.counts').text()
    expect(counts).toContain('Published posts2')
    expect(counts).toContain('Media5')
    const cant = w.find('[aria-labelledby="cant-bring"]').text()
    expect(cant).toContain('acme/pricing-table')
    expect(cant).toContain('[contact-form-7]')
    expect(cant).toContain('event (4)')
    expect(cant).toContain('PHP objects')
    expect(w.text()).not.toContain('core/paragraph: 9 uses, kept')
    expect(await serious(w.element.parentElement!)).toEqual([])
  })

  it('inventory: what the plugins hold, and adding their types', async () => {
    const withPlugins = (cr: { id: string; status: string } | null) => ({
      ...migration(),
      plugins: {
        summary: { acf: { mapped: 20, reported: 2 }, cf7: { mapped: 9 } },
        items: [
          { plugin: 'acf', source: 'field door_code (password) on event', status: 'reported' as const, detail: 'a password field: not imported' },
          { plugin: 'cf7', source: 'form Contact form 1', status: 'mapped' as const, detail: 'a form with 4 field(s)' },
        ],
        missing_schemas: ['schemas/site.event.toml'],
        change_request: cr,
      },
    })
    let proposed = false
    const { w, calls } = await open('inventory', {
      'GET /migrations/m1': () => ({ body: withPlugins(proposed ? { id: 'cr-1', status: 'checks' } : null) }),
      'POST /migrations/m1/plugin-schemas': () => {
        proposed = true
        return { status: 202, body: { change_request: 'cr-1' } }
      },
    })
    const sec = w.get('[aria-labelledby="plugins-h"]')
    expect(sec.text()).toContain('acf')
    expect(sec.find('details').text()).toContain('door_code (password) on event')
    expect(sec.find('details').text()).not.toContain('Contact form 1')
    expect(sec.text()).toContain('site.event')
    await sec.get('button').trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'POST' && c.url.endsWith('/plugin-schemas'))).toBe(true)
    expect(w.get('[aria-labelledby="plugins-h"] a').attributes('href')).toContain('/changes/cr-1')
    expect(await serious(w.element.parentElement!)).toEqual([])
  })

  it('mapping: renaming a field is saved and shown in the preview', async () => {
    const preview = { items: [{ wp_id: 7, wp_type: 'post', title: 'Rated', target: 'core.article', fields: {}, ext: { rating: 5 }, importer: {}, meta_skipped: {}, problems: {} }] }
    const { w, calls } = await open('mapping', {
      'PUT /migrations/m1/plan': (c) => ({ body: { plan: c.body } }),
      'GET /migrations/m1/preview': { body: preview },
    })
    const save = w.findAll('button').find((b) => b.text() === 'Save plan')!
    expect(save.attributes('disabled')).toBeDefined()

    // The importer's own key isn't editable.
    expect(w.find('[data-key="_thumbnail_id"]').text()).toContain('Set by the importer')
    // What keeping a field as extra data means, before anyone chooses it.
    expect(w.find('#ext-note').text()).toContain("the admin doesn't show or edit it")
    expect(w.find('#ext-note').text()).toContain('personal data')

    await w.find('[data-key="custom_rating"] input').setValue('rating')
    expect(w.text()).toContain('Unsaved changes')
    await save.trigger('click')
    await flushPromises()
    const put = calls.find((c) => c.method === 'PUT')!
    const body = put.body as { fields: { from: string; to: string; origin: string }[] }
    const rule = body.fields.find((f) => f.from === 'custom_rating')!
    expect(rule.to).toBe('rating')
    expect(rule.origin).toBe('user')

    await w.findAll('button').find((b) => b.text() === 'Preview')!.trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'GET' && c.url.includes('/preview?post_type=post'))).toBe(true)
    expect(w.find('[data-wp-id="7"]').text()).toContain('ext.rating')
    expect(w.find('[data-wp-id="7"]').text()).toContain('5')
    expect(await serious(w.element.parentElement!)).toEqual([])
  })

  it('mapping: a refused plan shows each problem by its row', async () => {
    const { w } = await open('mapping', {
      'PUT /migrations/m1/plan': {
        status: 422,
        body: { error: { code: 'validation_failed', message: 'Some fields are invalid.', fields: { 'fields.post.custom_rating': 'Use lowercase letters, digits and _.' } } },
      },
    })
    const input = w.find('[data-key="custom_rating"] input')
    await input.setValue('Bad Name')
    await w.findAll('button').find((b) => b.text() === 'Save plan')!.trigger('click')
    await flushPromises()
    expect(w.find('[role="alert"]').text()).toContain('1 row(s) need fixing')
    const err = w.find('[data-key="custom_rating"] .field__error')
    expect(err.text()).toContain('lowercase')
    expect(input.attributes('aria-describedby')).toBe(err.attributes('id'))
  })

  it('dry run: starts, polls to the end and shows the summary', async () => {
    let polls = 0
    const { w, calls } = await open('dry-run', {
      'POST /migrations/m1/dry-run': { status: 202, body: { run_id: 'r1' } },
      'GET /imports/r1': () => {
        polls++
        return polls === 1
          ? { body: { id: 'r1', status: 'running', progress: { done: 3, total: 10, phase: 'content' } } }
          : { body: { id: 'r1', status: 'done', progress: { done: 10, total: 10 }, report: { counts: { posts: 2, attachments: 5 }, items: [], skipped: [{ wp_id: 4, title: 'Gig', reason: 'No content type here matches it.' }], media_failures: [{ url: 'https://old.test/lost.jpg', reason: 'Not in the uploads copy.' }] } } }
      },
    })
    expect(w.text()).toContain('No uploads were provided')
    await w.findAll('button').find((b) => b.text() === 'Start dry run')!.trigger('click')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ reset: false, fetch_media: false, fetch_hosts: [] })
    expect(w.find('progress').exists()).toBe(true)
    await new Promise((r) => setTimeout(r, 1100))
    await flushPromises()
    expect(w.text()).toContain('Dry run finished.')
    expect(w.find('dl.counts').text()).toContain('posts2')
    expect(w.text()).toContain('lost.jpg')
    expect(w.text()).toContain('Gig: No content type here matches it.')
    expect(await serious(w.element.parentElement!)).toEqual([])
  })

  it('mapping: paths that stay on the old site are saved with the plan', async () => {
    const { w, calls } = await open('mapping', { 'PUT /migrations/m1/plan': (c) => ({ body: { plan: c.body } }) })
    await w.find('#keep-paths').setValue('/shop/\n\n  /forum/  ')
    await w.findAll('button').find((b) => b.text() === 'Save plan')!.trigger('click')
    await flushPromises()
    const body = calls.find((c) => c.method === 'PUT')!.body as { urls: { keep: string[] } }
    expect(body.urls.keep).toEqual(['/shop/', '/forum/'])
  })

  it('dry run: offloaded media hosts are offered and sent with the run', async () => {
    const mig = migration()
    mig.inventory.media.hosts = { 'old.test': 3, 'cdn.old.test': 2 }
    const { w, calls } = await (async () => {
      const mock = mockFetch({
        'GET /migrations/m1': { body: mig },
        'POST /migrations/m1/dry-run': { status: 202, body: { run_id: 'r2' } },
        'GET /imports/r2': { body: { id: 'r2', status: 'running' } },
      })
      const router = testRouter()
      await router.push('/migrate/m1?step=dry-run')
      const w = mount(MigrationView, { props: { id: 'm1' }, global: { plugins: [router] }, attachTo: document.body })
      await flushPromises()
      return { w, ...mock }
    })()
    const fetch = w.findAll('label.check').find((l) => l.text().includes('Fetch media'))!.find('input')
    await fetch.setValue(true)
    expect((w.find('#fetch-hosts').element as HTMLTextAreaElement).value).toBe('cdn.old.test')
    expect(w.text()).toContain('The export has media on cdn.old.test')
    await w.findAll('button').find((b) => b.text() === 'Start dry run')!.trigger('click')
    await flushPromises()
    expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ reset: false, fetch_media: true, fetch_hosts: ['cdn.old.test'] })
    w.unmount()
  })

  it('accounts: roles map, and the reset email is opt-in', async () => {
    const mig = migration()
    mig.inventory.users = { source: 'dump', total: 3, by_role: { administrator: 1, subscriber: 2 }, hash_formats: { phpass: 2, md5: 1 }, without_email: 0 }
    mig.plan.users = { roles: { administrator: 'admin', subscriber: 'skip' }, reset_email: false }
    const mock = mockFetch({ 'GET /migrations/m1': { body: mig }, 'PUT /migrations/m1/plan': (c) => ({ body: { plan: c.body } }) })
    const router = testRouter()
    await router.push('/migrate/m1?step=inventory')
    const w = mount(MigrationView, { props: { id: 'm1' }, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.text()).toContain('2 phpass, 1 md5')
    expect(w.find('[aria-labelledby="cant-bring"]').text()).toContain('2 account(s) with the WordPress role subscriber')
    await router.push('/migrate/m1?step=mapping')
    await flushPromises()
    await w.find('#role-subscriber').setValue('author')
    await w.findAll('label.check').find((l) => l.text().includes('password-reset'))!.find('input').setValue(true)
    await w.findAll('button').find((b) => b.text() === 'Save plan')!.trigger('click')
    await flushPromises()
    const body = mock.calls.find((c) => c.method === 'PUT')!.body as { users: { roles: Record<string, string>; reset_email: boolean } }
    expect(body.users).toEqual({ roles: { administrator: 'admin', subscriber: 'author' }, reset_email: true })
    expect(await serious(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('mapping: mapping a custom post type onto an existing type', async () => {
    const { w, calls } = await open('mapping', { 'PUT /migrations/m1/plan': (c) => ({ body: { plan: c.body } }) })
    await w.find('#type-0').setValue('core.page')
    await w.findAll('button').find((b) => b.text() === 'Save plan')!.trigger('click')
    await flushPromises()
    const body = calls.find((c) => c.method === 'PUT')!.body as { types: { from: string; action: string; to: string; needs_review: boolean }[] }
    expect(body.types[0]).toMatchObject({ from: 'event', action: 'import', to: 'core.page', needs_review: false })
  })

  it('report: unconverted content by item, and every old URL with filters', async () => {
    const m = migration()
    m.dry_run = {
      id: 'r1',
      status: 'done',
      plan_changed: false,
      staging_schema: 'staging_m1',
      report: {
        counts: { posts: 2 },
        items: [
          { wp_id: 7, wp_type: 'post', title: 'Pricing', old_path: '/2024/01/pricing/', warnings: [{ kind: 'unsupported_block', name: 'acme/pricing-table', message: 'Kept as HTML.' }] },
          { wp_id: 8, wp_type: 'page', title: 'Contact', warnings: [{ kind: 'unsupported_shortcode', name: 'contact-form-7', message: 'Kept as text.' }, { kind: 'note', name: '', message: 'Was password-protected.' }] },
        ],
      },
    }
    m.urls_staging = { run_id: 'r1', summary: { total: 3, ok: 1, redirect: 1, missing: 1, excluded: 0 } }
    const rows = [
      { url: '/2024/01/pricing/', kind: 'item', title: 'Pricing', status: 200, outcome: 'ok' },
      { url: '/?p=7', kind: 'short', title: 'Pricing', status: 200, redirects: ['301 /?p=7 → /2024/01/pricing'], outcome: 'redirect' },
      { url: '/shop/', kind: 'item', title: 'Shop', status: 404, outcome: 'missing' },
    ]
    const mock = mockFetch({
      'GET /migrations/m1': { body: m },
      'GET /migrations/m1/urls': (c) => {
        const outcome = new URL(c.url, 'http://x').searchParams.get('outcome')
        const items = rows.filter((r) => !outcome || r.outcome === outcome)
        return { body: { run_id: 'r1', summary: m.urls_staging!.summary, total: items.length, items } }
      },
    })
    const { w } = await mountAt('report', mock)
    await flushPromises()
    const text = w.text()
    expect(text).toContain('acme/pricing-table')
    expect(text).toContain('[contact-form-7]')
    expect(text).toContain('Pricing (/2024/01/pricing/)')
    expect(text).toContain('Contact: Was password-protected.')
    expect(text).toContain('1 old URL(s) would stop working')
    expect(w.findAll('tbody tr[data-outcome]').length).toBe(3)
    expect(w.find('tr[data-outcome="redirect"]').text()).toContain('/2024/01/pricing')
    await w.get('#url-outcome').setValue('missing')
    await flushPromises()
    const last = mock.calls.filter((c) => c.url.includes('/urls')).at(-1)!
    expect(last.url).toContain('outcome=missing')
    expect(last.url).toContain('report=staging')
    expect(w.findAll('tbody tr[data-outcome]').map((r) => r.attributes('data-outcome'))).toEqual(['missing'])
    expect(await serious(w.element.parentElement!)).toEqual([])
  })

  it('cutover: the import into the live site needs the password, then polls to the end', async () => {
    const m = migration()
    m.dry_run = { id: 'r1', status: 'done', plan_changed: false, staging_schema: 'staging_m1', report: { counts: {}, items: [] } }
    let polls = 0
    const mock = mockFetch({
      'GET /migrations/m1': () => ({ body: { ...m, urls_live: polls > 1 ? { run_id: 'c1', summary: { total: 10, ok: 6, redirect: 3, missing: 0, excluded: 1 } } : null } }),
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /migrations/m1/commit': { status: 202, body: { run_id: 'c1' } },
      'GET /imports/c1': () => {
        polls++
        return polls === 1
          ? { body: { id: 'c1', status: 'running', progress: { done: 1, total: 4, phase: 'content' } } }
          : { body: { id: 'c1', status: 'done', report: { counts: { posts: 2 }, items: [] } } }
      },
    })
    const { w } = await mountAt('cutover', mock)
    const button = () => w.findAll('button').find((b) => b.text() === 'Import into the live site')!
    expect(button().attributes('disabled')).toBeDefined()
    await w.get('input[type=checkbox]').setValue(true)
    await w.get('#commit-password').setValue('secret-pass')
    await w.get('form').trigger('submit')
    await flushPromises()
    expect(mock.calls.find((c) => c.url.includes('/auth/step-up'))!.body).toEqual({ password: 'secret-pass' })
    expect(mock.calls.some((c) => c.method === 'POST' && c.url.includes('/commit'))).toBe(true)
    expect(w.find('progress').exists()).toBe(true)
    await new Promise((r) => setTimeout(r, 1600))
    await flushPromises()
    expect(w.text()).toContain('Imported into the live site.')
    await new Promise((r) => setTimeout(r, 1600))
    await flushPromises()
    expect(w.text()).toContain('10 old URLs checked on the live site: 9 answer, 0 missing, 1 left out on purpose.')
    expect(w.text()).toContain('cms import parity')
    expect(await serious(w.element.parentElement!)).toEqual([])
  })

  it('cutover: refused until a dry run of the current plan is done', async () => {
    const { w } = await open('cutover')
    expect(w.text()).toContain('Run a dry run first')
    expect(w.findAll('button').some((b) => b.text() === 'Import into the live site')).toBe(false)
  })

  it('cutover: a newer export brings over what changed and lists deletions', async () => {
    const m = migration()
    m.dry_run = { id: 'r1', status: 'done', plan_changed: false, staging_schema: 'staging_m1', report: { counts: {}, items: [] } }
    m.commit = { id: 'c1', status: 'done', report: { counts: { created: 250 }, items: [] } }
    let polled = false
    const mock = mockFetch({
      'GET /migrations/m1': { body: m },
      'POST /auth/step-up': { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } },
      'POST /migrations/m1/delta': { status: 202, body: { run_id: 'c2' } },
      'GET /imports/c2': () => {
        polled = true
        return { body: { id: 'c2', status: 'done', report: { counts: { updated: 1, removed: 1 }, items: [], removed: [{ wp_id: 51, title: 'Wagga Wagga', reason: 'Deleted on the old site, so it was moved to the trash here (it can be restored).' }] } } }
      },
    })
    const { w } = await mountAt('cutover', mock)
    const submit = () => w.findAll('button').find((b) => b.text() === 'Bring over what changed')!
    expect(submit().attributes('disabled')).toBeDefined()
    const file = new File(['<rss/>'], 'newer.xml', { type: 'application/xml' })
    const input = w.get('#delta-wxr')
    Object.defineProperty(input.element, 'files', { value: [file] })
    await input.trigger('change')
    await w.get('#delta-password').setValue('secret-pass')
    await w.get('form[aria-labelledby="delta-h"]').trigger('submit')
    await flushPromises()
    const post = mock.calls.find((c) => c.url.includes('/delta'))!
    expect(post.method).toBe('POST')
    expect((post.body as FormData).get('wxr')).toBeInstanceOf(File)
    expect(polled).toBe(true)
    expect(w.text()).toContain('Deleted on the old site (1)')
    expect(w.text()).toContain('Wagga Wagga: Deleted on the old site')
    expect(await serious(w.element.parentElement!)).toEqual([])
  })

  it('source: reads the site over REST with an application password, and shows its errors', async () => {
    let fail = true
    const mock = mockFetch({
      'GET /migrations': { body: [] },
      'POST /migrations/rest': () => {
        if (fail) {
          fail = false
          return { status: 422, body: { error: { code: 'invalid', message: 'Check the form.', fields: { url: '127.0.0.1 resolves to a private address; refused' } } } }
        }
        return { status: 201, body: { id: 'm9' } }
      },
      'GET /migrations/m9': { body: migration() },
    })
    const router = testRouter()
    await router.push('/migrate')
    const w = mount(MigrationView, { props: {}, global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    await w.get('#rest-url').setValue('http://127.0.0.1')
    await w.get('#rest-user').setValue('admin')
    await w.get('#rest-password').setValue('abcd efgh ijkl')
    await w.get('form[aria-labelledby="rest-h"]').trigger('submit')
    await flushPromises()
    expect(w.text()).toContain('private address; refused')
    expect(w.get('#rest-url').attributes('aria-invalid')).toBe('true')
    expect(await serious(w.element.parentElement!)).toEqual([])
    await w.get('#rest-url').setValue('https://old.test')
    await w.get('form[aria-labelledby="rest-h"]').trigger('submit')
    await flushPromises()
    const post = mock.calls.filter((c) => c.url.includes('/migrations/rest')).at(-1)!
    expect(post.body).toEqual({ url: 'https://old.test', user: 'admin', app_password: 'abcd efgh ijkl' })
    expect(router.currentRoute.value.path).toBe('/migrate/m9')
    expect((w.get('#rest-password').element as HTMLInputElement).value).toBe('')
  })
})
