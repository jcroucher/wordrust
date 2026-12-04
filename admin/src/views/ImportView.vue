<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink, useRouter } from 'vue-router'
import { api, ApiError, type ImportRun } from '../api'
import { announce } from '../store'

const props = defineProps<{ runId?: string }>()
const router = useRouter()

/** Poll interval in ms. */
const POLL_MS = 1000

const wxr = ref<File | null>(null)
const uploads = ref<File | null>(null)
const usersFile = ref<File | null>(null)
const fetchMedia = ref(false)
const overwrite = ref(false)
const starting = ref(false)
const error = ref('')
const run = ref<ImportRun | null>(null)
const history = ref<ImportRun[]>([])
let timer: ReturnType<typeof setTimeout> | null = null

const finished = computed(() => run.value?.status === 'done' || run.value?.status === 'failed')
const percent = computed(() => {
  const p = run.value?.progress
  return p && p.total > 0 ? Math.min(100, Math.round((p.done / p.total) * 100)) : null
})
const warnedItems = computed(() => (run.value?.report?.items ?? []).filter((i) => i.warnings?.length))
const resetUsers = computed(() => (run.value?.report?.users_created ?? []).filter((u) => u.needs_reset !== false))

function pick(which: 'wxr' | 'uploads' | 'users', e: Event) {
  const f = (e.target as HTMLInputElement).files?.[0] ?? null
  if (which === 'wxr') wxr.value = f
  else if (which === 'users') usersFile.value = f
  else uploads.value = f
}

async function start() {
  if (!wxr.value) {
    error.value = 'Choose a WordPress export file (.xml) first.'
    return
  }
  error.value = ''
  starting.value = true
  try {
    const { run_id } = await api.startWxrImport({ wxr: wxr.value, uploads: uploads.value, users: usersFile.value, fetchMedia: fetchMedia.value, overwrite: overwrite.value })
    announce('Import started.')
    await router.push(`/import/${run_id}`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not start the import.'
  } finally {
    starting.value = false
  }
}

function stopPolling() {
  if (timer) clearTimeout(timer)
  timer = null
}

async function poll(id: string) {
  stopPolling()
  try {
    const r = await api.getImport(id)
    const was = run.value?.status
    run.value = r
    if (r.status === 'done' && was !== 'done') announce('Import finished.')
    if (r.status === 'failed' && was !== 'failed') announce('Import failed.')
    if (r.status !== 'done' && r.status !== 'failed' && props.runId === id) timer = setTimeout(() => poll(id), POLL_MS)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Lost contact with the server; retrying…'
    if (props.runId === id) timer = setTimeout(() => poll(id), POLL_MS * 3)
  }
}

async function loadHistory() {
  try {
    history.value = await api.listImports()
  } catch {
    history.value = []
  }
}

watch(
  () => props.runId,
  (id) => {
    stopPolling()
    run.value = null
    error.value = ''
    if (id) poll(id)
    else loadHistory()
  },
)

onMounted(() => {
  if (props.runId) poll(props.runId)
  else loadHistory()
})
onBeforeUnmount(stopPolling)


function editLink(type?: string | null, id?: string | null): string | null {
  return type && id ? `/content/${type}/${id}` : null
}
</script>

<template>
  <h1>Import from WordPress</h1>

  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

  <!-- Start form -->
  <template v-if="!runId">
    <p class="card" style="max-width: 720px">
      <strong>New:</strong> <RouterLink to="/migrate">the migration wizard</RouterLink> takes stock of an export and lets you decide where everything goes before anything is imported.
    </p>
    <form class="card stack" style="max-width: 720px" @submit.prevent="start">
      <p style="margin-top: 0">
        In WordPress, go to <strong>Tools → Export</strong>, choose <em>All content</em> and download the export file. Upload it here.
      </p>
      <div class="field">
        <label for="imp-wxr">WordPress export file (.xml)</label>
        <input id="imp-wxr" type="file" accept=".xml,application/xml,text/xml" required @change="pick('wxr', $event)" />
      </div>
      <div class="field">
        <label for="imp-uploads">Uploads folder as a .zip (optional)</label>
        <input id="imp-uploads" type="file" accept=".zip,application/zip" aria-describedby="imp-uploads-hint" @change="pick('uploads', $event)" />
        <p id="imp-uploads-hint" class="field__hint">A zip of <code>wp-content/uploads</code>. Without it, images can be fetched from the old site instead.</p>
      </div>
      <div class="field">
        <label for="imp-users">Users with their passwords (optional)</label>
        <input id="imp-users" type="file" accept=".sql,.csv,text/csv,application/sql" aria-describedby="imp-users-hint" @change="pick('users', $event)" />
        <p id="imp-users-hint" class="field__hint">A database dump (<code>wp db export</code>) or a CSV (<code>user_login,user_email,user_pass,role</code>). People keep their WordPress passwords.</p>
      </div>
      <label class="check"><input v-model="fetchMedia" type="checkbox" /> Fetch media from the original site</label>
      <label class="check"><input v-model="overwrite" type="checkbox" aria-describedby="imp-overwrite-hint" /> Overwrite items edited since the last import</label>
      <p id="imp-overwrite-hint" class="field__hint">Off by default, so a re-run never replaces your edits.</p>
      <div>
        <button type="submit" class="btn btn--primary" :disabled="starting || !wxr">{{ starting ? 'Starting…' : 'Run import' }}</button>
      </div>
    </form>

    <template v-if="history.length">
      <h2>Previous imports</h2>
      <table class="list">
        <thead>
          <tr><th scope="col">Started</th><th scope="col">Source</th><th scope="col">Status</th></tr>
        </thead>
        <tbody>
          <tr v-for="h in history" :key="h.id">
            <td><RouterLink :to="`/import/${h.id}`">{{ h.started_at ? new Date(h.started_at).toLocaleString() : h.id }}</RouterLink></td>
            <td>{{ h.source ?? '' }}</td>
            <td><span class="badge">{{ h.status }}</span></td>
          </tr>
        </tbody>
      </table>
    </template>
  </template>

  <!-- Run progress and report -->
  <template v-else>
    <p><RouterLink to="/import">← New import</RouterLink></p>
    <div v-if="!run" class="muted">Loading…</div>
    <template v-else>
      <div v-if="!finished" class="card" aria-busy="true">
        <p style="margin-top: 0">
          <strong>{{ run.status === 'queued' ? 'Waiting to start…' : 'Importing…' }}</strong>
          <template v-if="run.progress?.phase"> {{ run.progress.phase }}</template>
          <template v-if="run.progress"> ({{ run.progress.done }} of {{ run.progress.total }})</template>
        </p>
        <progress :value="percent ?? undefined" max="100" aria-label="Import progress">{{ percent ?? '' }}%</progress>
      </div>

      <div v-if="run.status === 'failed'" class="alert alert--error" role="alert">
        <strong>The import failed.</strong> {{ run.error ?? '' }} Anything imported before the failure is kept; running it again continues safely.
      </div>
      <div v-if="run.status === 'done'" class="alert alert--success">Import finished.</div>

      <template v-if="run.report">
        <h2>Summary</h2>
        <dl class="counts">
          <div v-for="(n, k) in run.report.counts" :key="k">
            <dt>{{ String(k).replace(/_/g, ' ') }}</dt>
            <dd>{{ n }}</dd>
          </div>
        </dl>

        <template v-if="warnedItems.length">
          <h2>Needs review ({{ warnedItems.length }})</h2>
          <p class="muted">These items imported, but contain content that was kept as HTML or couldn't be converted.</p>
          <table class="list">
            <thead>
              <tr><th scope="col">Item</th><th scope="col">What to check</th></tr>
            </thead>
            <tbody>
              <tr v-for="item in warnedItems" :key="`${item.wp_type}-${item.wp_id}`">
                <td>
                  <RouterLink v-if="editLink(item.target_type, item.target_id)" :to="editLink(item.target_type, item.target_id)!">{{ item.title || `#${item.wp_id}` }}</RouterLink>
                  <span v-else>{{ item.title || `#${item.wp_id}` }}</span>
                  <span class="muted"> ({{ item.wp_type }})</span>
                </td>
                <td>
                  <ul style="margin: 0; padding-left: 1.1rem">
                    <li v-for="(w, i) in item.warnings" :key="i">
                      <template v-if="w.name"><code>{{ w.name }}</code>: </template>{{ w.message }}
                    </li>
                  </ul>
                </td>
              </tr>
            </tbody>
          </table>
        </template>

        <template v-if="run.report.skipped?.length">
          <h2>Skipped ({{ run.report.skipped.length }})</h2>
          <ul>
            <li v-for="(s, i) in run.report.skipped" :key="i">{{ s.title || (s.wp_id ? `#${s.wp_id}` : 'Item') }}: {{ s.reason }}</li>
          </ul>
        </template>

        <template v-if="run.report.media_failures?.length">
          <h2>Media that couldn't be imported ({{ run.report.media_failures.length }})</h2>
          <ul>
            <li v-for="(m, i) in run.report.media_failures" :key="i"><code style="overflow-wrap: anywhere">{{ m.url }}</code>: {{ m.reason }}</li>
          </ul>
        </template>

        <template v-if="resetUsers.length">
          <h2>Users who need a password reset ({{ resetUsers.length }})</h2>
          <p class="muted">These accounts have no password here: the export has none (add a database dump to keep them), or the dump's was unusable.</p>
          <ul>
            <li v-for="u in resetUsers" :key="u.email">{{ u.display_name ? `${u.display_name} — ` : '' }}{{ u.email }}</li>
          </ul>
        </template>

        <template v-if="run.report.redirects?.length">
          <h2>Redirects created ({{ run.report.redirects.length }})</h2>
          <details>
            <summary>Show old → new URLs</summary>
            <table class="list" style="margin-top: 0.5rem">
              <thead>
                <tr><th scope="col">Old URL</th><th scope="col">New URL</th></tr>
              </thead>
              <tbody>
                <tr v-for="(r, i) in run.report.redirects" :key="i">
                  <td><code style="overflow-wrap: anywhere">{{ r.from }}</code></td>
                  <td><a :href="r.to" target="_blank" rel="noopener">{{ r.to }}</a></td>
                </tr>
              </tbody>
            </table>
          </details>
        </template>
      </template>
    </template>
  </template>
</template>
