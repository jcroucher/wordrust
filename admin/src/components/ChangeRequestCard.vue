<script setup lang="ts">
// The change-request card (E12-04, E12-08, E12-09, E09d-04): the conversation,
// the plan with [Approve plan], the review (diff, checks, preview) with
// [Approve & deploy] (password step-up) and [Request changes], and resume or
// discard for interrupted changes. Approving and deploying are human actions:
// the agent has no way to do either.
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { api, ApiError, type ChangeRequestCard, type ChangeRequestStatus } from '../api'
import { announce, store } from '../store'
import { STATUS_LABEL } from '../changes'

const props = defineProps<{ id: string }>()
const emit = defineEmits<{ changed: [] }>()

const card = ref<ChangeRequestCard | null>(null)
const loading = ref(true)
const error = ref('')
const busy = ref(false)
const actionError = ref('')
const reply = ref('')
const planComments = ref('')
const feedback = ref('')
const password = ref('')
const steppedUpUntil = ref(0)
const confirming = ref(false)
const confirmHeading = ref<HTMLElement | null>(null)
/** What the approver typed for each module whose data this release purges. */
const purgeTyped = ref<Record<string, string>>({})
const purges = computed(() => card.value?.purges ?? [])
const purgesConfirmed = computed(() => purges.value.every((m) => purgeTyped.value[m]?.trim() === m))

const isAdmin = computed(() => store.user?.role === 'admin')
const perfReason = ref('')
const pendingCrates = computed(() => (card.value?.crate_requests ?? []).filter((c) => c.status === 'pending'))
const newBudget = ref<number | null>(null)
/** The agent stopped at its budget (E12-11). */
const budgetPause = computed(() => {
  const p = pending.value
  if (!p || p.kind !== 'budget_reached' || p.answered) return null
  return p.prompt as { spent_micros: number | null; tokens: number | null; budget_micros: number; priced: boolean }
})
const KIND_LABEL: Record<string, string> = {
  context: 'Context',
  request: 'Request',
  message: 'Messages',
  tool_call: 'Tool calls',
  tool_result: 'Tool results',
}
function size(bytes: number | undefined, tokens: number | undefined): string {
  if (tokens !== undefined) return `~${tokens.toLocaleString()} tokens`
  if (bytes === undefined) return ''
  return bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KB`
}
/** The slow pages, when the perf budget is the only failed check (E11-11). */
const perfOnly = computed(() => {
  const steps = card.value?.checks?.steps ?? []
  const failed = steps.filter((s) => s.status === 'failed')
  return failed.length === 1 && failed[0].name === 'perf' && !card.value?.perf_accepted ? failed[0] : null
})
const cr = computed(() => card.value?.change_request ?? null)
const status = computed<ChangeRequestStatus | null>(() => cr.value?.status ?? null)
const pending = computed(() => card.value?.run?.pending ?? null)
const needsPassword = computed(() => steppedUpUntil.value <= Date.now())

/** States where the builder works without waiting for anyone. */
const WORKING = new Set(['intake', 'plan_approved', 'implementing', 'checks', 'approved', 'merged'])

const conversation = computed(() =>
  (card.value?.events ?? []).filter((e) => e.kind === 'message' || e.kind === 'transition'),
)

const questions = computed(() => {
  const p = pending.value
  if (!p || p.kind !== 'questions' || p.answered) return []
  const q = (p.prompt as { questions?: { id: string; text: string }[] } | null)?.questions
  return q ?? []
})

const canReply = computed(
  () => isAdmin.value && !!pending.value && !pending.value.answered && ['questions', 'message'].includes(pending.value.kind),
)
const terminal = computed(() => ['discarded', 'rolled_back', 'released', 'monitored', 'merged', 'approved'].includes(status.value ?? ''))

function badgeClass(s: string | null): string {
  if (s === 'released' || s === 'monitored') return 'badge badge--published'
  if (s === 'failed' || s === 'rolled_back' || s === 'interrupted') return 'badge badge--danger'
  if (s === 'ready' || s === 'planned') return 'badge badge--attention'
  return 'badge badge--draft'
}

function money(micros: number | null | undefined): string {
  if (micros === null || micros === undefined) return 'not priced'
  return `$${(micros / 1_000_000).toFixed(2)}`
}

function eventText(e: ChangeRequestCard['events'][number]): string {
  if (e.kind === 'message') return String((e.data as { text?: string }).text ?? '')
  return `Now ${STATUS_LABEL[e.to ?? ''] ?? e.to}`
}

let timer: ReturnType<typeof setTimeout> | null = null
function schedule() {
  if (timer) clearTimeout(timer)
  timer = null
  if (status.value && WORKING.has(status.value)) timer = setTimeout(() => void load(false), 3000)
}

async function load(showSpinner = true) {
  if (showSpinner) loading.value = true
  error.value = ''
  try {
    card.value = await api.changeRequestCard(props.id)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'The change request could not be loaded.'
  } finally {
    loading.value = false
    schedule()
  }
}

async function act(fn: () => Promise<unknown>, done: string) {
  busy.value = true
  actionError.value = ''
  try {
    await fn()
    announce(done)
    emit('changed')
    await load(false)
  } catch (e) {
    actionError.value = e instanceof Error ? e.message : 'That didn’t work.'
  } finally {
    busy.value = false
  }
}

function sendReply() {
  const text = reply.value.trim()
  if (!text) return
  void act(() => api.replyToAgent(props.id, text), 'Sent to the agent.').then(() => (reply.value = ''))
}

function approvePlan() {
  void act(() => api.approvePlan(props.id, planComments.value.trim() || undefined), 'Plan approved. The agent is implementing it.')
}

function revisePlan() {
  const c = planComments.value.trim()
  if (!c) {
    actionError.value = 'Say what should change in the plan.'
    return
  }
  void act(() => api.revisePlan(props.id, c), 'Sent back to the agent with your comments.')
}

function requestChanges() {
  const f = feedback.value.trim()
  if (!f) {
    actionError.value = 'Say what should change.'
    return
  }
  void act(() => api.requestChanges(props.id, f), 'Changes requested.').then(() => (feedback.value = ''))
}

async function startApproval() {
  confirming.value = true
  password.value = ''
  purgeTyped.value = {}
  actionError.value = ''
  await nextTick()
  confirmHeading.value?.focus()
}

async function approveAndDeploy() {
  busy.value = true
  actionError.value = ''
  try {
    if (needsPassword.value) {
      const s = await api.stepUp(password.value)
      steppedUpUntil.value = Date.parse(s.stepped_up_until)
    }
    await api.approveAndDeploy(props.id, purges.value.filter((m) => purgeTyped.value[m]?.trim() === m))
    confirming.value = false
    announce('Approved. The change is being merged and deployed.')
    emit('changed')
    await load(false)
  } catch (e) {
    if (e instanceof ApiError && e.code === 'step_up_required') {
      steppedUpUntil.value = 0
      actionError.value = 'Confirm your password to approve.'
    } else if (e instanceof ApiError && e.code === 'invalid_credentials') {
      actionError.value = 'That password isn’t right.'
    } else {
      actionError.value = e instanceof Error ? e.message : 'The approval failed.'
    }
  } finally {
    busy.value = false
  }
}

async function acceptPerf() {
  const reason = perfReason.value.trim()
  if (!reason) {
    actionError.value = 'Say why the slowdown is acceptable.'
    return
  }
  busy.value = true
  actionError.value = ''
  try {
    if (needsPassword.value) {
      const s = await api.stepUp(password.value)
      steppedUpUntil.value = Date.parse(s.stepped_up_until)
    }
    await api.acceptPerf(props.id, reason)
    perfReason.value = ''
    announce('Slowdown accepted for this commit. The agent can submit it now.')
    emit('changed')
    await load(false)
  } catch (e) {
    if (e instanceof ApiError && e.code === 'step_up_required') {
      steppedUpUntil.value = 0
      actionError.value = 'Confirm your password to accept the slowdown.'
    } else if (e instanceof ApiError && e.code === 'invalid_credentials') {
      actionError.value = 'That password isn’t right.'
    } else {
      actionError.value = e instanceof Error ? e.message : 'That didn’t work.'
    }
  } finally {
    busy.value = false
  }
}

async function approveCrate(name: string) {
  busy.value = true
  actionError.value = ''
  try {
    if (needsPassword.value) {
      const s = await api.stepUp(password.value)
      steppedUpUntil.value = Date.parse(s.stepped_up_until)
    }
    await api.approveCrate(props.id, name)
    announce(`${name} is on the allow-list. The mirror syncs it next.`)
    emit('changed')
    await load(false)
  } catch (e) {
    if (e instanceof ApiError && e.code === 'step_up_required') {
      steppedUpUntil.value = 0
      actionError.value = 'Confirm your password to approve the crate.'
    } else if (e instanceof ApiError && e.code === 'invalid_credentials') {
      actionError.value = 'That password isn’t right.'
    } else {
      actionError.value = e instanceof Error ? e.message : 'That didn’t work.'
    }
  } finally {
    busy.value = false
  }
}

function raiseBudget() {
  const usd = Number(newBudget.value)
  if (!Number.isFinite(usd) || usd <= 0) {
    actionError.value = 'Enter a budget in dollars.'
    return
  }
  void act(() => api.raiseBudget(props.id, usd), `Budget raised to $${usd.toFixed(2)}. The agent carries on.`).then(() => (newBudget.value = null))
}

function resume() {
  void act(() => api.resumeChangeRequest(props.id), 'Resumed. The agent continues where it stopped.')
}

function discard() {
  void act(() => api.discardChangeRequest(props.id), 'Discarded.')
}

function widenScope() {
  void act(() => api.widenScope(props.id), 'Scope widened. The next checks run allows any file.')
}

async function openPreview() {
  try {
    const p = await api.previewLink(props.id)
    window.open(p.url, '_blank', 'noopener')
  } catch (e) {
    actionError.value = e instanceof Error ? e.message : 'The preview isn’t available.'
  }
}

watch(() => props.id, () => void load(), { immediate: true })
onBeforeUnmount(() => {
  if (timer) clearTimeout(timer)
})
</script>

<template>
  <section class="card stack cr-card" aria-labelledby="cr-heading">
    <p v-if="loading" class="muted">Loading the change…</p>
    <div v-else-if="error" class="alert alert--error" role="alert">{{ error }}</div>
    <template v-else-if="cr && card">
      <div class="cr-card__head">
        <h2 id="cr-heading">{{ cr.title }}</h2>
        <span :class="badgeClass(cr.status)">{{ STATUS_LABEL[cr.status] ?? cr.status }}</span>
      </div>
      <p class="muted">
        {{ card.run ? `${card.run.model} · ${card.run.turns} model turns · ${card.run.iterations} of 8 build runs` : cr.source === 'external' ? 'External commits (no agent)' : 'No agent run yet' }}
        · {{ card.usage.input_tokens + card.usage.output_tokens }} tokens · {{ money(card.usage.cost_micros) }}
      </p>

      <div v-if="cr.failure && (cr.status === 'failed' || cr.status === 'rolled_back')" class="alert alert--error" role="alert">
        <strong>{{ cr.status === 'rolled_back' ? 'Rolled back automatically' : 'Stopped' }}:</strong> {{ cr.failure }}
      </div>
      <div v-if="card.model_score?.warn" class="alert alert--warning" role="note" data-test="model-score">
        <template v-if="card.model_score.score === null">
          {{ card.model_score.model }} hasn't been through the agent eval, so how well it handles changes like this is unknown. Review its work closely.
        </template>
        <template v-else>
          {{ card.model_score.model }} scored {{ Math.round(card.model_score.score * 100) }}% ({{ card.model_score.passed }} of {{ card.model_score.total }} tasks) on the agent eval, below the 80% this site expects. Review its work closely, or switch to a stronger model.
        </template>
      </div>
      <div v-if="cr.scope" class="alert alert--info" role="note" data-test="scope">
        Asked about the {{ cr.scope.label }} in the {{ cr.scope.template }} template. It may change only:
        <ul>
          <li v-for="f in cr.scope.files" :key="f"><code>{{ f }}</code></li>
        </ul>
        <button v-if="!terminal" type="button" class="btn btn--small" :disabled="busy" @click="widenScope">Widen the scope</button>
      </div>
      <div v-if="cr.status === 'interrupted'" class="alert alert--warning" role="note">
        The builder restarted while working on this change. Its work so far is kept; resume it or discard it.
      </div>

      <h3>Conversation</h3>
      <ol class="cr-log" aria-label="Conversation">
        <li v-for="e in conversation" :key="e.id" :class="['cr-log__item', `cr-log__item--${e.kind}`, `cr-log__item--${(e.data as { role?: string }).role ?? 'system'}`]">
          <span class="cr-log__who">{{ e.kind === 'message' ? ((e.data as { role?: string }).role === 'assistant' ? 'Agent' : (e.actor ?? 'You')) : 'Status' }}</span>
          <span class="cr-log__text">{{ eventText(e) }}</span>
        </li>
      </ol>

      <section v-if="budgetPause" class="alert alert--warning stack" aria-labelledby="cr-budget-heading">
        <h3 id="cr-budget-heading">Paused at its budget</h3>
        <p v-if="budgetPause.priced">
          This change has spent {{ money(budgetPause.spent_micros) }} of its {{ money(budgetPause.budget_micros) }} budget.
        </p>
        <p v-else>This change has used {{ (budgetPause.tokens ?? 0).toLocaleString() }} tokens, its budget for this unpriced model.</p>
        <form v-if="isAdmin" class="toolbar-row" @submit.prevent="raiseBudget">
          <div class="field">
            <label for="cr-budget">New budget (US$)</label>
            <input id="cr-budget" v-model.number="newBudget" type="number" min="0.01" step="0.01" required />
          </div>
          <button type="submit" class="btn" :disabled="busy">Raise the budget</button>
        </form>
      </section>

      <section v-if="pendingCrates.length" class="card stack" aria-labelledby="cr-crates-heading">
        <h3 id="cr-crates-heading">Crates the agent asked for</h3>
        <p>These aren't on your site's crate allow-list. Approving one lets any change use it once the mirror has synced; this change still needs your approval.</p>
        <ul>
          <li v-for="c in pendingCrates" :key="c.name">
            <code>{{ c.name }}</code> {{ c.version }}: {{ c.reason }}
            <button v-if="isAdmin" type="button" class="btn" :disabled="busy" @click="approveCrate(c.name)">Approve {{ c.name }}</button>
          </li>
        </ul>
        <div v-if="isAdmin && needsPassword" class="field">
          <label for="cr-crate-password">Your password (approving a crate needs it)</label>
          <input id="cr-crate-password" v-model="password" type="password" autocomplete="current-password" />
        </div>
      </section>

      <form v-if="canReply" class="stack" @submit.prevent="sendReply">
        <ul v-if="questions.length" class="cr-questions" aria-label="The agent asks">
          <li v-for="q in questions" :key="q.id">{{ q.text }}</li>
        </ul>
        <div class="field">
          <label for="cr-reply">{{ questions.length ? 'Your answers' : 'Reply to the agent' }}</label>
          <textarea id="cr-reply" v-model="reply" rows="3" required />
        </div>
        <div class="toolbar-row">
          <button type="submit" class="btn btn--primary" :disabled="busy">Send</button>
        </div>
      </form>

      <template v-if="cr.plan">
        <h3>Plan</h3>
        <p>{{ cr.plan.summary }}</p>
        <dl class="cr-facts">
          <div>
            <dt>Rust build needed</dt>
            <dd><span :class="cr.plan.compile_needed ? 'badge badge--draft' : 'badge'">{{ cr.plan.compile_needed ? 'Yes' : 'No' }}</span></dd>
          </div>
          <div>
            <dt>Migration</dt>
            <dd>{{ cr.plan.migration_class === 'none' ? 'None' : cr.plan.migration_class }}</dd>
          </div>
          <div v-if="cr.plan.schema_diff && cr.plan.schema_diff !== 'none'">
            <dt>Schema</dt>
            <dd>{{ cr.plan.schema_diff }}</dd>
          </div>
          <div>
            <dt>New capabilities</dt>
            <dd>{{ cr.plan.capability_diff.length ? cr.plan.capability_diff.join(', ') : 'None' }}</dd>
          </div>
          <div v-if="cr.plan.impact?.modules?.length">
            <dt>Modules</dt>
            <dd>{{ cr.plan.impact.modules.join(', ') }}</dd>
          </div>
          <div v-if="cr.plan.builder_estimate">
            <dt>Estimate</dt>
            <dd>
              about {{ cr.plan.builder_estimate.expected_iterations }} build runs, {{ cr.plan.builder_estimate.tokens.toLocaleString() }} tokens,
              {{ money(cr.plan.builder_estimate.micros) }}
            </dd>
          </div>
        </dl>
        <details v-if="cr.plan.scaffold" open>
          <summary>New modules ({{ Object.keys(cr.plan.scaffold.module_toml).length }}): written by the builder on approval</summary>
          <p>The builder writes these files from the approved plan; the agent can't change them.</p>
          <ul>
            <li v-for="f in cr.plan.scaffold.files" :key="f"><code>{{ f }}</code></li>
          </ul>
          <template v-for="(text, id) in cr.plan.scaffold.module_toml" :key="id">
            <h4><code>modules/{{ id }}/module.toml</code></h4>
            <pre class="cr-manifest" tabindex="0" :aria-label="`module.toml of ${id}`"><code>{{ text }}</code></pre>
          </template>
        </details>
        <details>
          <summary>Files ({{ cr.plan.files.length }})</summary>
          <ul>
            <li v-for="f in cr.plan.files" :key="f"><code>{{ f }}</code></li>
          </ul>
        </details>
        <ul v-if="cr.plan.risks?.length" aria-label="Risks">
          <li v-for="r in cr.plan.risks" :key="r">{{ r }}</li>
        </ul>
        <form v-if="isAdmin && cr.status === 'planned'" class="stack" @submit.prevent="approvePlan">
          <div class="field">
            <label for="cr-plan-comments">Comments (optional for approval)</label>
            <textarea id="cr-plan-comments" v-model="planComments" rows="2" />
          </div>
          <div class="toolbar-row">
            <button type="submit" class="btn btn--primary" :disabled="busy">Approve plan</button>
            <button type="button" class="btn" :disabled="busy" @click="revisePlan">Revise plan</button>
          </div>
        </form>
      </template>

      <template v-if="cr.review">
        <h3>Review</h3>
        <p v-if="cr.summary"><strong>{{ cr.summary }}</strong></p>
        <p v-if="cr.review.test_notes">{{ cr.review.test_notes }}</p>
        <p v-if="cr.source === 'external'" class="alert alert--warning">
          These commits weren't made here ({{ cr.request ?? 'from outside' }}). They went through the same checks; read the diff before approving.
        </p>
        <template v-if="cr.review.capabilities?.length">
          <h4>Capability changes</h4>
          <ul class="cr-capabilities">
            <li v-for="m in cr.review.capabilities" :key="m.dir">
              <strong>{{ m.module }}</strong>
              <span class="muted"> ({{ m.status === 'added' ? 'new module' : m.status === 'removed' ? 'module removed' : 'changed' }})</span>
              <p v-if="m.error" class="alert alert--error">module.toml doesn't parse: {{ m.error }}</p>
              <ul>
                <li v-for="c in m.added" :key="c.raw" class="cr-capability cr-capability--added">
                  <span class="badge badge--warning">New capability</span> <code>{{ c.raw }}</code>
                  {{ c.label }}: {{ c.description }}
                </li>
                <li v-for="c in m.removed" :key="c" class="cr-capability">
                  <span class="badge">Removed</span> <code>{{ c }}</code>
                </li>
              </ul>
            </li>
          </ul>
        </template>
        <template v-if="cr.review.dependencies?.length">
          <h4>Dependency changes</h4>
          <ul class="cr-capabilities">
            <li v-for="d in cr.review.dependencies" :key="`${d.module}/${d.name}`" :class="d.status === 'added' ? 'cr-capability cr-capability--added' : 'cr-capability'">
              <span :class="d.status === 'added' ? 'badge badge--warning' : 'badge'">{{ d.status === 'added' ? 'New crate' : d.status === 'removed' ? 'Removed' : 'Changed' }}</span>
              <code>{{ d.name }}</code> {{ d.after ?? d.before }} <span class="muted">in {{ d.module }}</span>
            </li>
          </ul>
        </template>
        <h4>Changed files</h4>
        <ul class="cr-files">
          <li v-for="f in cr.review.files" :key="f.path"><code>{{ f.path }}</code> <span class="muted">{{ f.status }}</span></li>
        </ul>
        <details>
          <summary>Show the diff</summary>
          <pre class="cr-diff" tabindex="0" aria-label="Diff">{{ cr.review.patch }}</pre>
        </details>
      </template>

      <template v-if="card.checks">
        <h4>Checks <span :class="card.checks.ok ? 'badge badge--published' : 'badge badge--danger'">{{ card.checks.ok ? 'Green' : 'Red' }}</span></h4>
        <table class="cr-checks">
          <caption class="visually-hidden">Checks gate steps</caption>
          <thead>
            <tr>
              <th scope="col">Step</th>
              <th scope="col">Module</th>
              <th scope="col">Result</th>
              <th scope="col">Time</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(s, i) in card.checks.steps" :key="i">
              <td>{{ s.name }}</td>
              <td>{{ s.module ?? '—' }}</td>
              <td :title="s.summary">{{ s.status }}</td>
              <td>{{ (s.duration_ms / 1000).toFixed(1) }} s</td>
            </tr>
          </tbody>
        </table>
        <p v-if="card.perf_accepted" class="muted">
          Slowdown accepted for this commit: “{{ card.perf_accepted.reason }}”
        </p>
        <section v-if="perfOnly && isAdmin" class="card stack" aria-labelledby="cr-perf-heading">
          <h4 id="cr-perf-heading">Pages are slower than the live site</h4>
          <ul>
            <li v-for="(d, i) in perfOnly.diagnostics ?? []" :key="i">{{ d.message }}</li>
          </ul>
          <p>Ask for changes to fix it, or accept it for this commit. Accepting is recorded in the audit log.</p>
          <form class="stack" @submit.prevent="acceptPerf">
            <label class="field">
              <span class="field__label">Why is the slowdown acceptable?</span>
              <textarea v-model="perfReason" rows="2" maxlength="2000" required></textarea>
            </label>
            <label v-if="needsPassword" class="field">
              <span class="field__label">Your password</span>
              <input v-model="password" type="password" autocomplete="current-password" required />
            </label>
            <p><button type="submit" class="btn" :disabled="busy">Accept the slowdown</button></p>
          </form>
        </section>
      </template>

      <details v-if="card.run?.exposure" class="cr-exposure">
        <summary>What was sent to {{ card.run.provider }} ({{ size(card.run.exposure.bytes, undefined) }}, {{ card.run.exposure.redactions }} values redacted)</summary>
        <table class="cr-checks">
          <caption class="visually-hidden">Data sent to the AI provider</caption>
          <thead>
            <tr>
              <th scope="col">What</th>
              <th scope="col">Name</th>
              <th scope="col">Times</th>
              <th scope="col">Size</th>
              <th scope="col">Redacted</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(c, i) in card.run.exposure.components" :key="i">
              <td>{{ KIND_LABEL[c.kind] ?? c.kind }}</td>
              <td>{{ c.name }}</td>
              <td>{{ c.count ?? 1 }}</td>
              <td>{{ size(c.bytes, c.tokens) }}</td>
              <td>{{ c.redactions ?? 0 }}</td>
            </tr>
          </tbody>
        </table>
      </details>

      <p v-if="card.preview && cr.status === 'ready'">
        <button type="button" class="btn" @click="openPreview">Open the preview</button>
        <span class="muted"> Synthetic data only.</span>
      </p>

      <p v-if="card.release">
        Release: <span :class="badgeClass(card.release.status === 'active' ? 'released' : card.release.status)">{{ card.release.status }}</span>
        <span v-if="card.release.rollback_reason"> — {{ card.release.rollback_reason }}</span>
      </p>

      <div v-if="actionError && !confirming" class="field__error" role="alert">{{ actionError }}</div>

      <template v-if="isAdmin && cr.status === 'ready'">
        <section v-if="confirming" class="card stack" aria-labelledby="cr-approve-heading" @keydown.esc="confirming = false">
          <h3 id="cr-approve-heading" ref="confirmHeading" tabindex="-1">Approve and deploy this change?</h3>
          <p>The builder merges it into the site’s history, then it goes live without a restart. If its error rate rises, it rolls back automatically.</p>
          <form @submit.prevent="approveAndDeploy">
            <div v-if="purges.length" class="alert alert--error stack" role="alert">
              <p>
                <strong>This release erases data for good.</strong>
                It removes {{ purges.join(', ') }}, whose data is set to be purged: its items, their history,
                and its jobs, email and settings are deleted once it goes live. Older backups keep a copy for the
                grace period (<code>cms backup purges</code>), so cancel there if this is a mistake.
              </p>
              <div v-for="m in purges" :key="m" class="field">
                <label :for="`cr-purge-${m}`">Type <code>{{ m }}</code> to confirm</label>
                <input :id="`cr-purge-${m}`" v-model="purgeTyped[m]" type="text" autocomplete="off" spellcheck="false" required />
              </div>
            </div>
            <div v-if="needsPassword" class="field">
              <label for="cr-password">Your password</label>
              <input id="cr-password" v-model="password" type="password" autocomplete="current-password" required />
              <p class="field__hint">Approving needs your password again (valid for five minutes).</p>
            </div>
            <p v-if="actionError" class="field__error" role="alert">{{ actionError }}</p>
            <div class="toolbar-row">
              <button type="submit" class="btn btn--primary" :disabled="busy || !purgesConfirmed">{{ busy ? 'Approving…' : 'Approve & deploy' }}</button>
              <button type="button" class="btn" :disabled="busy" @click="confirming = false">Cancel</button>
            </div>
          </form>
        </section>
        <div v-else class="toolbar-row">
          <button type="button" class="btn btn--primary" @click="startApproval">Approve & deploy…</button>
        </div>
        <form v-if="!confirming && cr.source !== 'external'" class="stack" @submit.prevent="requestChanges">
          <div class="field">
            <label for="cr-feedback">Request changes</label>
            <textarea id="cr-feedback" v-model="feedback" rows="2" />
          </div>
          <div class="toolbar-row">
            <button type="submit" class="btn" :disabled="busy">Request changes</button>
          </div>
        </form>
      </template>

      <form v-if="isAdmin && cr.status === 'failed' && cr.source !== 'external'" class="stack" @submit.prevent="requestChanges">
        <div class="field">
          <label for="cr-retry">Tell the agent what to try next</label>
          <textarea id="cr-retry" v-model="feedback" rows="2" />
        </div>
        <div class="toolbar-row">
          <button type="submit" class="btn" :disabled="busy">Try again</button>
        </div>
      </form>

      <div v-if="isAdmin && !terminal" class="toolbar-row">
        <button
          v-if="cr.status === 'interrupted'"
          type="button"
          class="btn btn--primary"
          :disabled="busy"
          @click="resume"
        >
          Resume
        </button>
        <button type="button" class="btn btn--danger" :disabled="busy" @click="discard">Discard</button>
      </div>
    </template>
  </section>
</template>

<style scoped>
.cr-capabilities ul {
  list-style: none;
  padding-left: 0;
}
.cr-capability {
  padding: 0.35rem 0.5rem;
  margin: 0.25rem 0;
}
/* Not colour alone: the badge says "New capability". */
.cr-capability--added {
  background: var(--warning-soft);
  border-left: 4px solid var(--warning);
}
.cr-card__head {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
  align-items: center;
  justify-content: space-between;
}
.cr-card__head h2 {
  margin: 0;
}
.cr-log {
  list-style: none;
  padding: 0;
  margin: 0;
  display: grid;
  gap: 0.4rem;
}
.cr-log__item {
  display: grid;
  grid-template-columns: 5rem 1fr;
  gap: 0.5rem;
}
.cr-log__item--transition {
  color: var(--text-muted);
  font-size: 0.85rem;
}
.cr-log__who {
  font-weight: 600;
}
.cr-log__text {
  white-space: pre-wrap;
}
.cr-facts {
  display: flex;
  flex-wrap: wrap;
  gap: 0.25rem 1.5rem;
  margin: 0;
}
.cr-facts dt {
  color: var(--text-muted);
  font-size: 0.8rem;
}
.cr-facts dd {
  margin: 0;
}
.cr-diff,
.cr-manifest {
  max-height: 24rem;
  overflow: auto;
  font-size: 0.8rem;
}
.cr-checks {
  border-collapse: collapse;
  width: 100%;
  font-size: 0.9rem;
}
.cr-checks th,
.cr-checks td {
  text-align: left;
  padding: 0.25rem 0.5rem;
  border-bottom: 1px solid var(--border, #ddd);
}
.badge--danger {
  background: var(--danger-soft);
  border-color: var(--danger);
}
.badge--attention {
  background: var(--success-soft);
}
</style>
