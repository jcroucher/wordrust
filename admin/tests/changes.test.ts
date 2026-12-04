import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import axe from 'axe-core'
import ChangeRequestsView from '../src/views/ChangeRequestsView.vue'
import ChangeRequestCard from '../src/components/ChangeRequestCard.vue'
import { setCsrfToken, type ChangeRequest, type ChangeRequestCard as Card } from '../src/api'
import { store } from '../src/store'
import { mockFetch, testRouter } from './helpers'

beforeEach(() => {
  store.user = { id: 'u1', email: 'a@example.com', display_name: 'Ada', role: 'admin' }
  store.checked = true
  setCsrfToken('csrf-1')
  document.documentElement.lang = 'en'
  HTMLCanvasElement.prototype.getContext = (() => null) as unknown as HTMLCanvasElement['getContext']
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

function cr(over: Partial<ChangeRequest> = {}): ChangeRequest {
  return {
    id: 'cr_1',
    title: 'Tell attendees how many places are left',
    status: 'planned',
    source: 'chat',
    request: 'When someone RSVPs, tell them how many places are left.',
    commit_sha: null,
    artifact_hash: null,
    plan: {
      summary: 'After an RSVP, tell the attendee how many places are left.',
      impact: { modules: ['events'] },
      files: ['modules/events/src/lib.rs', 'modules/events/tests/rsvp.rs'],
      schema_diff: 'none',
      migration_class: 'none',
      capability_diff: [],
      compile_needed: true,
      risks: ['Clients see a new field.'],
      builder_estimate: { model: 'claude-opus-5-5', expected_iterations: 4, tokens: 264000, micros: 500000 },
    },
    summary: null,
    review: null,
    failure: null,
    interrupted_from: null,
    model: 'fixture/claude-opus-5-5',
    merged_sha: null,
    release_id: null,
    created_at: '2026-10-14T09:00:00Z',
    updated_at: '2026-10-14T09:01:00Z',
    ...over,
  }
}

function card(over: Partial<ChangeRequest> = {}, extra: Partial<Card> = {}): Card {
  const c = cr(over)
  return {
    change_request: c,
    run: {
      state: 'waiting',
      provider: 'fixture',
      model: 'claude-opus-5-5',
      iterations: 1,
      turns: 2,
      error: null,
      pending: c.status === 'planned' ? { kind: 'plan', prompt: c.plan, answered: false } : null,
      context: { sections: [{ name: 'policy', tokens: 400, truncated: false }], budget: 60000 },
    },
    usage: { input_tokens: 2400, output_tokens: 600, cost_micros: 21600, calls: 2 },
    checks: null,
    preview: false,
    release: null,
    events: [
      { id: 1, kind: 'message', from: null, to: 'intake', data: { role: 'user', text: c.request }, at: c.created_at, actor: 'Ada' },
      { id: 2, kind: 'message', from: null, to: null, data: { role: 'assistant', text: 'I’ll read the RSVP command.' }, at: c.created_at, actor: null },
      { id: 3, kind: 'transition', from: 'intake', to: 'planned', data: {}, at: c.created_at, actor: null },
    ],
    ...extra,
  }
}

const READY = {
  status: 'ready' as const,
  commit_sha: 'abc123',
  artifact_hash: 'ff'.repeat(32),
  summary: 'events: tell attendees how many places are left',
  review: {
    files: [
      { path: 'modules/events/src/lib.rs', status: 'modified' },
      { path: 'modules/events/tests/rsvp.rs', status: 'modified' },
    ],
    patch: '+    pub remaining: Option<u64>,\n',
    test_notes: 'Native tests and test-host pass.',
  },
}

const CHECKS = {
  ok: true,
  sha: 'abc123',
  sandbox: 'local-unsafe-dev',
  steps: [
    { name: 'fmt', module: null, status: 'passed' as const, summary: 'ok', duration_ms: 900 },
    { name: 'clippy', module: 'events', status: 'passed' as const, summary: 'ok', duration_ms: 9000 },
    { name: 'build-wasm', module: 'events', status: 'passed' as const, summary: 'ok', duration_ms: 12000 },
  ],
}

async function mountCard(routes: Parameters<typeof mockFetch>[0], id = 'cr_1') {
  const mock = mockFetch(routes)
  const router = testRouter()
  await router.push(`/changes/${id}`)
  const w = mount(ChangeRequestCard, { props: { id }, global: { plugins: [router] }, attachTo: document.body })
  await flushPromises()
  return { w, ...mock }
}

async function serious(el: Element) {
  const res = await axe.run(el, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return res.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical').map((v) => v.id)
}

describe('AI changes', () => {
  it('sends a chat request and opens the new change request', async () => {
    let created = false
    const { calls } = mockFetch({
      'GET /change-requests': () => ({ body: { items: created ? [cr({ status: 'intake', plan: null })] : [] } }),
      'POST /change-requests': () => {
        created = true
        return { status: 201, body: cr({ status: 'intake', plan: null }) }
      },
      'GET /change-requests/cr_1/card': { body: card({ status: 'intake', plan: null }) },
    })
    const router = testRouter()
    await router.push('/changes')
    const w = mount(ChangeRequestsView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.text()).toContain('No changes yet.')
    await w.find('#ask-change').setValue('When someone RSVPs, tell them how many places are left.')
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.method === 'POST' && c.url.endsWith('/change-requests'))!
    expect(post.body).toEqual({ message: 'When someone RSVPs, tell them how many places are left.' })
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    expect(router.currentRoute.value.fullPath).toBe('/changes/cr_1')
    expect(w.findAll('li')).toHaveLength(1)
    w.unmount()
  })

  it('says when the agent is offline and keeps the form from sending', async () => {
    const { calls } = mockFetch({
      'GET /change-requests': { body: { items: [cr()] } },
      'GET /agent/status': {
        body: { online: false, reason: 'provider_failed', provider: 'anthropic', model: 'm', error: 'transport: connection refused', error_at: '2026-10-31T00:00:00Z' },
      },
    })
    const router = testRouter()
    await router.push('/changes')
    const w = mount(ChangeRequestsView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    const notice = w.find('[role="status"]')
    expect(notice.text()).toContain('The AI agent is offline.')
    expect(notice.text()).toContain('The AI provider can’t be reached.')
    expect(notice.text()).toContain('transport: connection refused')
    expect(w.find('#ask-change').attributes('disabled')).toBeDefined()
    expect(w.find('button[type="submit"]').attributes('disabled')).toBeDefined()
    // The change requests themselves still show.
    expect(w.text()).toContain('Plan ready for review')
    await w.find('form').trigger('submit')
    expect(calls.some((c) => c.method === 'POST')).toBe(false)
    w.unmount()
  })

  it('shows no offline notice while the agent is online, or when its status is unknown', async () => {
    for (const status of [{ body: { online: true, reason: null, provider: 'anthropic', model: 'm', error: null, error_at: null } }, { status: 500, body: {} }]) {
      mockFetch({ 'GET /change-requests': { body: { items: [] } }, 'GET /agent/status': status })
      const router = testRouter()
      await router.push('/changes')
      const w = mount(ChangeRequestsView, { global: { plugins: [router] }, attachTo: document.body })
      await flushPromises()
      expect(w.text()).not.toContain('offline')
      expect(w.find('#ask-change').attributes('disabled')).toBeUndefined()
      w.unmount()
    }
  })

  it('hides the chat form from editors', async () => {
    store.user = { id: 'u2', email: 'e@example.com', display_name: 'Ed', role: 'editor' }
    mockFetch({ 'GET /change-requests': { body: { items: [cr()] } } })
    const router = testRouter()
    await router.push('/changes')
    const w = mount(ChangeRequestsView, { global: { plugins: [router] }, attachTo: document.body })
    await flushPromises()
    expect(w.find('#ask-change').exists()).toBe(false)
    expect(w.text()).toContain('Plan ready for review')
    w.unmount()
  })

  it('shows the plan with its compile and capability facts, and approves it', async () => {
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': { body: card() },
      'POST /change-requests/cr_1/plan/approve': { body: { ok: true } },
    })
    const text = w.text()
    expect(text).toContain('Plan ready for review')
    expect(text).toContain('After an RSVP, tell the attendee')
    expect(text).toContain('Rust build needed')
    expect(text).toContain('Yes')
    expect(text).toContain('New capabilities')
    expect(text).toContain('None')
    expect(text).toContain('modules/events/src/lib.rs')
    expect(text).toContain('Clients see a new field.')
    expect(text).toContain('I’ll read the RSVP command.')
    expect(text).toContain('$0.02')
    expect(await serious(w.element.parentElement!)).toEqual([])
    await w.findAll('button').find((b) => b.text() === 'Approve plan')!.trigger('submit')
    await w.find('form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.url.endsWith('/plan/approve'))!
    expect(post.method).toBe('POST')
    expect(post.body).toEqual({})
    w.unmount()
  })

  it('shows a new module’s manifest exactly as the builder will write it', async () => {
    const manifest = 'id = "events"\ncapabilities = ["objects:events.*:rw"]\n'
    const base = cr()
    const plan = {
      ...base.plan!,
      capability_diff: ['events: objects:events.*:rw'],
      new_modules: [{ id: 'events', capabilities: ['objects:events.*:rw'], object_types: ['events.event'] }],
      scaffold: { files: ['modules/events/Cargo.toml', 'modules/events/module.toml', 'Cargo.toml', 'site-types/'], module_toml: { events: manifest } },
    }
    const { w } = await mountCard({ 'GET /change-requests/cr_1/card': { body: card({ plan }) } })
    const text = w.text()
    expect(text).toContain('events: objects:events.*:rw')
    expect(text).toContain('New modules (1): written by the builder on approval')
    expect(text).toContain('modules/events/module.toml')
    expect(w.find('pre.cr-manifest').text()).toBe(manifest.trim())
    expect(await serious(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('asks for comments before revising a plan', async () => {
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': { body: card() },
      'POST /change-requests/cr_1/plan/revise': { body: { ok: true } },
    })
    const revise = w.findAll('button').find((b) => b.text() === 'Revise plan')!
    await revise.trigger('click')
    expect(w.find('[role="alert"]').text()).toContain('Say what should change')
    await w.find('#cr-plan-comments').setValue('Also email them.')
    await revise.trigger('click')
    await flushPromises()
    expect(calls.find((c) => c.url.endsWith('/plan/revise'))!.body).toEqual({ comments: 'Also email them.' })
    w.unmount()
  })

  it('answers the agent’s questions', async () => {
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': {
        body: card(
          { status: 'intake', plan: null },
          {
            run: {
              state: 'waiting',
              provider: 'fixture',
              model: 'm',
              iterations: 0,
              turns: 1,
              error: null,
              pending: { kind: 'questions', prompt: { questions: [{ id: 'a', text: 'Which events?' }] }, answered: false },
              context: { sections: [], budget: 1 },
            },
          },
        ),
      },
      'POST /change-requests/cr_1/messages': { body: { ok: true } },
    })
    expect(w.text()).toContain('Which events?')
    await w.find('#cr-reply').setValue('All of them.')
    await w.find('form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.url.endsWith('/messages'))!.body).toEqual({ message: 'All of them.' })
    w.unmount()
  })

  it('reviews a ready change: diff, checks, then approve & deploy with the password', async () => {
    let approved = false
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': () => ({
        body: card(approved ? { ...READY, status: 'approved' } : READY, { checks: CHECKS, preview: true }),
      }),
      'POST /auth/step-up': (c) =>
        (c.body as { password: string }).password === 'pw'
          ? { body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } }
          : { status: 401, body: { error: { code: 'invalid_credentials', message: 'nope' } } },
      'POST /change-requests/cr_1/approve-deploy': () => {
        approved = true
        return { status: 202, body: { status: 'approved', commit_sha: 'abc123' } }
      },
    })
    const text = w.text()
    expect(text).toContain('Ready for review')
    expect(text).toContain('modules/events/tests/rsvp.rs')
    expect(w.find('.cr-diff').text()).toContain('pub remaining')
    expect(w.findAll('.cr-checks tbody tr')).toHaveLength(3)
    expect(text).toContain('Green')
    expect(text).toContain('Open the preview')

    await w.findAll('button').find((b) => b.text() === 'Approve & deploy…')!.trigger('click')
    await flushPromises()
    expect(document.activeElement?.id).toBe('cr-approve-heading')
    expect(await serious(w.element.parentElement!)).toEqual([])

    await w.find('#cr-password').setValue('bad')
    await w.find('section[aria-labelledby="cr-approve-heading"] form').trigger('submit')
    await flushPromises()
    expect(w.text()).toContain('isn’t right')
    expect(calls.some((c) => c.url.endsWith('/approve-deploy'))).toBe(false)

    await w.find('#cr-password').setValue('pw')
    await w.find('section[aria-labelledby="cr-approve-heading"] form').trigger('submit')
    await flushPromises()
    const post = calls.find((c) => c.url.endsWith('/approve-deploy'))!
    expect(post.method).toBe('POST')
    expect(post.headers['X-CSRF-Token']).toBe('csrf-1')
    expect(w.text()).toContain('Approved')
    expect(w.findAll('button').some((b) => b.text().startsWith('Approve & deploy'))).toBe(false)
    w.unmount()
  })

  it('highlights new capabilities on an external change and offers no agent rework', async () => {
    const external = {
      ...READY,
      source: 'external',
      request: 'Pulled 1a2b from /srv/remotes/site.git (main)',
      plan: null,
      review: {
        ...READY.review,
        capabilities: [
          {
            dir: 'events',
            module: 'events',
            status: 'changed' as const,
            added: [{ raw: 'http:api.example.com', label: 'Web requests to api.example.com', description: 'Make web requests to this one host.' }],
            removed: ['jobs'],
            error: null,
          },
        ],
      },
    }
    const { w } = await mountCard({
      'GET /change-requests/cr_1/card': { body: card(external, { checks: CHECKS, run: null }) },
    })
    const text = w.text()
    expect(text).toContain('These commits weren’t made here'.replace('’', "'"))
    expect(text).toContain('External commits (no agent)')
    const added = w.find('.cr-capability--added')
    expect(added.text()).toContain('New capability')
    expect(added.text()).toContain('http:api.example.com')
    expect(text).toContain('Removed')
    expect(w.find('#cr-feedback').exists()).toBe(false)
    expect(w.findAll('button').some((b) => b.text() === 'Approve & deploy…')).toBe(true)
    expect(await serious(w.element.parentElement!)).toEqual([])
    w.unmount()
  })

  it('accepts a slowdown only with a reason and the password, then shows it accepted', async () => {
    let accepted: { by: string; reason: string; at: string } | null = null
    const slow = {
      ...CHECKS,
      ok: false,
      steps: [
        ...CHECKS.steps,
        {
          name: 'perf',
          module: null,
          status: 'failed' as const,
          summary: 'Failed: 1 pages are slower than main.',
          duration_ms: 30000,
          diagnostics: [{ level: 'error', message: 'GET /: p95 21.6 ms, 2.9 ms on main (+638%)' }],
        },
      ],
    }
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': () => ({
        body: card({ status: 'implementing' }, { checks: slow, perf_accepted: accepted }),
      }),
      'POST /auth/step-up': () => ({ body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } }),
      'POST /change-requests/cr_1/accept-perf': (c) => {
        accepted = { by: 'u1', reason: (c.body as { reason: string }).reason, at: '2026-10-19T00:00:00Z' }
        return { body: { sha: 'abc123', accepted: true } }
      },
    })
    expect(w.text()).toContain('Pages are slower than the live site')
    expect(w.text()).toContain('GET /: p95 21.6 ms, 2.9 ms on main (+638%)')
    expect(await serious(w.element.parentElement!)).toEqual([])
    const form = w.find('section[aria-labelledby="cr-perf-heading"] form')
    await w.find('section[aria-labelledby="cr-perf-heading"] textarea').setValue('The counter is the point.')
    await w.find('section[aria-labelledby="cr-perf-heading"] input[type="password"]').setValue('pw')
    await form.trigger('submit')
    await flushPromises()
    const stepUp = calls.findIndex((c) => c.url.endsWith('/auth/step-up'))
    const accept = calls.findIndex((c) => c.url.endsWith('/accept-perf'))
    expect(stepUp).toBeGreaterThanOrEqual(0)
    expect(accept).toBeGreaterThan(stepUp)
    expect(calls[accept].body).toEqual({ reason: 'The counter is the point.' })
    expect(w.text()).toContain('Slowdown accepted for this commit: “The counter is the point.”')
    expect(w.find('section[aria-labelledby="cr-perf-heading"]').exists()).toBe(false)
    w.unmount()
  })

  it('offers no slowdown acceptance when other checks failed too, or to editors', async () => {
    const mixed = {
      ...CHECKS,
      ok: false,
      steps: [
        { name: 'clippy', module: 'events', status: 'failed' as const, summary: 'Failed', duration_ms: 1 },
        { name: 'perf', module: null, status: 'failed' as const, summary: 'Failed', duration_ms: 1 },
      ],
    }
    const { w } = await mountCard({
      'GET /change-requests/cr_1/card': () => ({ body: card({ status: 'implementing' }, { checks: mixed }) }),
    })
    expect(w.find('section[aria-labelledby="cr-perf-heading"]').exists()).toBe(false)
    w.unmount()
  })

  it('raises the budget of a paused change and lists what was sent to the provider', async () => {
    const paused = card({ status: 'implementing' })
    paused.run!.pending = { kind: 'budget_reached', prompt: { spent_micros: 8_000_000, tokens: 2_000_000, budget_micros: 5_000_000, priced: true }, answered: false }
    paused.run!.exposure = {
      components: [
        { kind: 'context', name: 'policy', tokens: 400 },
        { kind: 'tool_result', name: 'repo_read', count: 2, bytes: 5300, redactions: 1 },
      ],
      bytes: 5300,
      redactions: 1,
    }
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': () => ({ body: paused }),
      'POST /change-requests/cr_1/budget': () => ({ body: { budget_micros: 20_000_000 } }),
    })
    expect(w.text()).toContain('spent $8.00 of its $5.00 budget')
    expect(w.text()).toContain('What was sent to fixture (5.2 KB, 1 values redacted)')
    expect(w.findAll('.cr-exposure tbody tr')).toHaveLength(2)
    expect(await serious(w.element.parentElement!)).toEqual([])
    await w.find('#cr-budget').setValue('20')
    await w.find('section[aria-labelledby="cr-budget-heading"] form').trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.url.endsWith('/budget'))!.body).toEqual({ usd: 20 })
    w.unmount()
  })

  it('shows new crates in the review and approves a requested one', async () => {
    const ready = {
      ...READY,
      review: {
        ...READY.review!,
        dependencies: [{ module: 'events', name: 'itoa', status: 'added' as const, before: null, after: '1' }],
        needs_approval: ['new crate: itoa 1'],
      },
    }
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': () => ({
        body: card(ready, { crate_requests: [{ name: 'left-pad', version: '1', reason: 'pad strings', status: 'pending' }] }),
      }),
      'POST /auth/step-up': () => ({ body: { stepped_up_until: new Date(Date.now() + 300_000).toISOString() } }),
      'POST /change-requests/cr_1/crates/left-pad/approve': () => ({ body: { crate: 'left-pad', approved: true } }),
    })
    expect(w.text()).toContain('Dependency changes')
    expect(w.text()).toMatch(/New crate\s*itoa\s*1\s*in events/)
    expect(w.text()).toContain('Crates the agent asked for')
    expect(await serious(w.element.parentElement!)).toEqual([])
    await w.find('#cr-crate-password').setValue('pw')
    await w.findAll('button').find((b) => b.text() === 'Approve left-pad')!.trigger('click')
    await flushPromises()
    const stepUp = calls.findIndex((c) => c.url.endsWith('/auth/step-up'))
    const approve = calls.findIndex((c) => c.url.endsWith('/crates/left-pad/approve') && c.method === 'POST')
    expect(stepUp).toBeGreaterThanOrEqual(0)
    expect(approve).toBeGreaterThan(stepUp)
    w.unmount()
  })

  it('requests changes on a ready change', async () => {
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': { body: card(READY, { checks: CHECKS }) },
      'POST /change-requests/cr_1/request-changes': { body: { ok: true } },
    })
    await w.find('#cr-feedback').setValue('Also show it on the event page.')
    await w.findAll('button').find((b) => b.text() === 'Request changes')!.trigger('submit')
    await w.findAll('form').at(-1)!.trigger('submit')
    await flushPromises()
    expect(calls.find((c) => c.url.endsWith('/request-changes'))!.body).toEqual({ feedback: 'Also show it on the event page.' })
    w.unmount()
  })

  it('offers resume and discard for an interrupted change', async () => {
    const { w, calls } = await mountCard({
      'GET /change-requests/cr_1/card': { body: card({ status: 'interrupted', interrupted_from: 'implementing' }) },
      'POST /change-requests/cr_1/resume': { body: { ok: true } },
    })
    expect(w.find('[role="note"]').text()).toContain('builder restarted')
    expect(w.findAll('button').some((b) => b.text() === 'Discard')).toBe(true)
    await w.findAll('button').find((b) => b.text() === 'Resume')!.trigger('click')
    await flushPromises()
    expect(calls.some((c) => c.method === 'POST' && c.url.endsWith('/resume'))).toBe(true)
    w.unmount()
  })

  it('explains an automatic rollback', async () => {
    const { w } = await mountCard({
      'GET /change-requests/cr_1/card': {
        body: card(
          { ...READY, status: 'rolled_back', failure: 'Automatic rollback: module trap rate 100.0% over 12 calls.' },
          { release: { id: 'r1', status: 'rolled_back', rollback_reason: 'Automatic rollback: module trap rate 100.0% over 12 calls.', failure: null } },
        ),
      },
    })
    expect(w.find('[role="alert"]').text()).toContain('Rolled back automatically')
    expect(w.find('[role="alert"]').text()).toContain('trap rate')
    expect(w.findAll('button').some((b) => b.text() === 'Discard')).toBe(false)
    w.unmount()
  })
  it('warns when the run’s model scored low on the agent eval, or was never scored', async () => {
    const run = card().run
    for (const [score, text] of [
      [{ model: 'small-1', score: 0.5, passed: 5, total: 10, at: '2026-10-19T00:00:00Z', warn: true }, 'scored 50% (5 of 10 tasks)'],
      [{ model: 'new-1', score: null, warn: true }, 'been through the agent eval'],
    ] as const) {
      const { w } = await mountCard({ 'GET /change-requests/cr_1/card': { body: card({}, { run, model_score: score }) } })
      expect(w.find('[data-test="model-score"]').text()).toContain(text)
      w.unmount()
    }
    const { w } = await mountCard({
      'GET /change-requests/cr_1/card': {
        body: card({}, { model_score: { model: 'big-1', score: 0.9, passed: 9, total: 10, at: '2026-10-19T00:00:00Z', warn: false } }),
      },
    })
    expect(w.find('[data-test="model-score"]').exists()).toBe(false)
    w.unmount()
  })
})
