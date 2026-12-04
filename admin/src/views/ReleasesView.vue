<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from 'vue'
import { api, ApiError, type MigrationRun, type Release } from '../api'
import { announce, store } from '../store'

const items = ref<Release[]>([])
const activeId = ref<string | null>(null)
const windowSize = ref<number | undefined>(undefined)
const loading = ref(true)
const error = ref('')

// Rolling back: a confirm form, with the password when step-up is needed.
// `target`: back (or forward) to this earlier release; otherwise the live
// release goes back to the one before it.
const confirming = ref<Release | null>(null)
const target = ref(false)
const steppedUpUntil = ref<number>(0)
const password = ref('')
const reason = ref('')
const busy = ref(false)
const formError = ref('')
const confirmHeading = ref<HTMLElement | null>(null)

const isAdmin = computed(() => store.user?.role === 'admin')
const needsPassword = computed(() => steppedUpUntil.value <= Date.now())

const STATUS_LABEL: Record<string, string> = {
  pending: 'Pending',
  migrating: 'Migrating',
  compiling: 'Compiling',
  verifying: 'Verifying',
  active: 'Live',
  superseded: 'Replaced',
  failed: 'Failed',
  rolled_back: 'Rolled back',
}

function badgeClass(r: Release): string {
  if (r.status === 'active') return 'badge badge--published'
  if (r.status === 'failed' || r.status === 'rolled_back') return 'badge badge--danger'
  if (r.status === 'superseded') return 'badge'
  return 'badge badge--draft'
}

function when(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : '—'
}

/** "site.note v2 → v3, backfill: 1,200 rows copied (step 1 of 2), running". */
function migrationText(m: MigrationRun): string {
  const versions = m.from_version === null ? `created at v${m.to_version}` : `v${m.from_version} → v${m.to_version}`
  const parts = [`${m.type_id} ${versions}`]
  if (m.steps > 0) {
    const step = m.status === 'running' ? ` (step ${Math.min(m.step + 1, m.steps)} of ${m.steps})` : ''
    parts.push(`backfill: ${m.rows.toLocaleString()} rows copied${step}`)
  }
  parts.push(m.status === 'running' ? 'in progress' : m.status === 'failed' ? `failed: ${m.error ?? ''}` : 'done')
  return parts.join(', ')
}

function short(sha: string): string {
  return sha.slice(0, 12)
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    const t = await api.releases()
    items.value = t.items
    activeId.value = t.active_id
    windowSize.value = t.rollback_window
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Releases could not be loaded.'
  } finally {
    loading.value = false
  }
}

async function startRollback(r: Release, toThis = false) {
  confirming.value = r
  target.value = toThis
  password.value = ''
  reason.value = ''
  formError.value = ''
  await nextTick()
  confirmHeading.value?.focus()
}

function cancel() {
  confirming.value = null
}

async function confirmRollback() {
  const r = confirming.value
  if (!r) return
  busy.value = true
  formError.value = ''
  try {
    if (needsPassword.value) {
      const s = await api.stepUp(password.value)
      steppedUpUntil.value = Date.parse(s.stepped_up_until)
    }
    if (target.value) {
      await api.reactivateRelease(r.id, reason.value.trim() || undefined)
      confirming.value = null
      announce(`Release ${short(r.commit_sha)} is live again.`)
    } else {
      const res = await api.rollbackRelease(r.id, reason.value.trim() || undefined)
      confirming.value = null
      announce(res.active_id ? 'Rolled back to the previous release.' : 'Rolled back. The site runs without a release.')
    }
    await load()
  } catch (e) {
    if (e instanceof ApiError && e.code === 'step_up_required') {
      steppedUpUntil.value = 0
      formError.value = 'Confirm your password to roll back.'
    } else if (e instanceof ApiError && e.code === 'invalid_credentials') {
      formError.value = 'That password isn’t right.'
    } else {
      formError.value = e instanceof Error ? e.message : 'The rollback failed.'
    }
  } finally {
    busy.value = false
  }
}

/** An earlier release that was live: in the window (can be made live again) or not. */
function earlier(r: Release): boolean {
  return r.id !== activeId.value && r.activated_at !== null && r.in_window !== undefined
}

onMounted(load)
</script>

<template>
  <div class="page-head">
    <h1>Releases</h1>
    <button type="button" class="btn" :disabled="loading" @click="load">Refresh</button>
  </div>

  <div class="alert alert--warning" role="note">
    Rolling back changes the site’s code, templates and theme only. Content, uploads and other data written since stay as
    they are. To undo data, restore a backup.
  </div>

  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>
  <p v-else-if="loading" class="muted">Loading releases…</p>
  <p v-else-if="!items.length" class="muted">No releases yet. Approved changes appear here once they’re deployed.</p>

  <section
    v-if="confirming"
    class="card stack"
    aria-labelledby="rollback-heading"
    @keydown.esc="cancel"
  >
    <h2 v-if="target" id="rollback-heading" ref="confirmHeading" tabindex="-1">
      Make release {{ short(confirming.commit_sha) }} live again?
    </h2>
    <h2 v-else id="rollback-heading" ref="confirmHeading" tabindex="-1">Roll back release {{ short(confirming.commit_sha) }}?</h2>
    <p v-if="target">
      The live release is replaced by this one. Releases in between stay in the history. This takes a few seconds and
      doesn’t restart anything.
    </p>
    <p v-else>
      The site goes back to
      {{ confirming.previous_id ? 'the release before it' : 'how it ran before any release' }}. This takes a few seconds and
      doesn’t restart anything.
    </p>
    <form @submit.prevent="confirmRollback">
      <div v-if="needsPassword" class="field">
        <label for="rollback-password">Your password</label>
        <input id="rollback-password" v-model="password" type="password" autocomplete="current-password" required />
        <p class="field__hint">Rolling back needs your password again (valid for five minutes).</p>
      </div>
      <div class="field">
        <label for="rollback-reason">Reason (optional)</label>
        <input id="rollback-reason" v-model="reason" type="text" maxlength="500" />
      </div>
      <p v-if="formError" class="field__error" role="alert">{{ formError }}</p>
      <div class="toolbar-row">
        <button type="submit" class="btn btn--danger" :disabled="busy">
          {{ busy ? 'Rolling back…' : target ? 'Make it live' : 'Roll back' }}
        </button>
        <button type="button" class="btn" :disabled="busy" @click="cancel">Cancel</button>
      </div>
    </form>
  </section>

  <ol v-if="items.length" class="timeline" aria-label="Releases, newest first">
    <li v-for="r in items" :key="r.id" class="card timeline__item" :aria-current="r.id === activeId ? 'true' : undefined">
      <div class="timeline__head">
        <span :class="badgeClass(r)">{{ STATUS_LABEL[r.status] ?? r.status }}</span>
        <strong>{{ r.change_request?.title ?? 'Release' }}</strong>
        <code :title="r.commit_sha">{{ short(r.commit_sha) }}</code>
      </div>
      <dl class="timeline__meta">
        <div>
          <dt>Created</dt>
          <dd>{{ when(r.created_at) }}</dd>
        </div>
        <div v-if="r.activated_at">
          <dt>Went live</dt>
          <dd>{{ when(r.activated_at) }}</dd>
        </div>
        <div v-if="r.approved_by">
          <dt>Approved by</dt>
          <dd>{{ r.approved_by }}</dd>
        </div>
        <div v-if="r.modules.length">
          <dt>Modules</dt>
          <dd>{{ r.modules.map((m) => `${m.id} ${m.version}`).join(', ') }}</dd>
        </div>
        <div v-if="r.migrations?.length">
          <dt>Migrations</dt>
          <dd>
            <ul class="timeline__migrations">
              <li v-for="m in r.migrations" :key="m.type_id + m.started_at">{{ migrationText(m) }}</li>
            </ul>
          </dd>
        </div>
      </dl>
      <p v-if="r.status === 'rolled_back'" class="timeline__why">
        <strong>{{ r.rolled_back_automatically ? 'Rolled back automatically' : `Rolled back by ${r.rolled_back_by ?? 'an admin'}` }}:</strong>
        {{ r.rollback_reason }}
      </p>
      <p v-if="r.status === 'failed'" class="timeline__why"><strong>Failed:</strong> {{ r.failure }}</p>
      <div v-if="isAdmin && r.id === activeId && !confirming" class="toolbar-row">
        <button type="button" class="btn btn--danger" @click="startRollback(r)">Roll back release</button>
      </div>
      <div v-else-if="isAdmin && earlier(r) && !confirming" class="toolbar-row">
        <button
          v-if="r.in_window"
          type="button"
          class="btn"
          :aria-label="`Roll back to release ${short(r.commit_sha)}`"
          @click="startRollback(r, true)"
        >
          Roll back to this release
        </button>
        <template v-else>
          <button type="button" class="btn" disabled :aria-describedby="`window-${r.id}`">Roll back to this release</button>
          <span :id="`window-${r.id}`" class="muted">
            Outside the rollback window (the last {{ windowSize ?? 10 }} live releases). Deploy it again instead.
          </span>
        </template>
      </div>
    </li>
  </ol>
</template>

<style scoped>
.timeline {
  list-style: none;
  padding: 0;
  margin: 1rem 0 0;
  display: grid;
  gap: 0.75rem;
}
.timeline__head {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
  align-items: center;
}
.timeline__meta {
  display: flex;
  flex-wrap: wrap;
  gap: 0.25rem 1.5rem;
  margin: 0.5rem 0 0;
  font-size: 0.9rem;
}
.timeline__meta dt {
  color: var(--text-muted);
  font-size: 0.8rem;
}
.timeline__meta dd {
  margin: 0;
}
.timeline__why {
  margin: 0.5rem 0 0;
}
.timeline__migrations {
  margin: 0;
  padding-left: 1.1rem;
}
.timeline__item:has(button[disabled]) {
  opacity: 0.7;
}
.timeline__item[aria-current='true'] {
  border-color: var(--success);
}
.badge--danger {
  background: var(--danger-soft);
  border-color: var(--danger);
}
</style>
