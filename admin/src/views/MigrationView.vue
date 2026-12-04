<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import { api, ApiError, type FieldRule, type ImportRun, type MappedItem, type MappingPlan, type Migration, type MigrationSummary, type TypeRule, type UrlPage } from '../api'
import { announce } from '../store'
import { useStepUp } from '../stepUp'

const props = defineProps<{ id?: string }>()
const route = useRoute()
const router = useRouter()

const file = ref<File | null>(null)
const uploadsZip = ref<File | null>(null)
const usersFile = ref<File | null>(null)
const starting = ref(false)
const error = ref('')
const history = ref<MigrationSummary[]>([])

const m = ref<Migration | null>(null)
const plan = ref<MappingPlan | null>(null)
const dirty = ref(false)
const saving = ref(false)
const errors = ref<Record<string, string>>({})

const previewType = ref('')
const previewId = ref('')
const previewItems = ref<MappedItem[] | null>(null)
const previewing = ref(false)

type Step = 'inventory' | 'mapping' | 'dry-run' | 'report' | 'cutover'
const STEPS: Step[] = ['inventory', 'mapping', 'dry-run', 'report', 'cutover']
const step = computed<Step>(() => (STEPS.includes(route.query.step as Step) ? (route.query.step as Step) : 'inventory'))

/** Dry run (E14-05): the latest run into the staging site, polled while it runs. */
const run = ref<ImportRun | null>(null)
const startingRun = ref(false)
const resetStaging = ref(false)
const fetchMedia = ref(false)
/** Attachment hosts other than the site's own: offloaded media (a CDN or bucket). */
const offloadHosts = computed(() => {
  const i = inv.value
  if (!i?.media.hosts) return []
  const site = (() => {
    try {
      return new URL(i.source.site_url).hostname.replace(/^www\./, '')
    } catch {
      return ''
    }
  })()
  return Object.keys(i.media.hosts).filter((h) => h !== site)
})
const fetchHostsText = ref('')
let timer: ReturnType<typeof setTimeout> | null = null
const running = computed(() => run.value?.status === 'queued' || run.value?.status === 'running')
const runPercent = computed(() => {
  const p = run.value?.progress
  return p && p.total > 0 ? Math.min(100, Math.round((p.done / p.total) * 100)) : null
})
function stopPolling() {
  if (timer) clearTimeout(timer)
  timer = null
}
async function poll(runId: string) {
  stopPolling()
  try {
    const was = run.value?.status
    run.value = await api.getImport(runId)
    if (run.value.status === 'done' && was !== 'done') announce('Dry run finished.')
    if (run.value.status === 'failed' && was !== 'failed') announce('Dry run failed.')
    if (running.value) timer = setTimeout(() => poll(runId), 1000)
  } catch {
    timer = setTimeout(() => poll(runId), 3000)
  }
}
async function startDryRun() {
  if (!props.id) return
  if (dirty.value) {
    error.value = 'Save the mapping plan first: the dry run uses the saved plan.'
    return
  }
  startingRun.value = true
  error.value = ''
  try {
    const fetchHosts = fetchHostsText.value.split(/[\s,]+/).map((h) => h.trim()).filter(Boolean)
    const { run_id } = await api.startDryRun(props.id, { reset: resetStaging.value, fetchMedia: fetchMedia.value, fetchHosts })
    announce('Dry run started.')
    run.value = { id: run_id, status: 'queued' }
    if (m.value) m.value.dry_run = null
    poll(run_id)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not start the dry run.'
  } finally {
    startingRun.value = false
  }
}
onBeforeUnmount(stopPolling)
function go(s: Step) {
  router.push({ query: { ...route.query, step: s } })
}

/** Report (E14-13): what needs a look, and every old URL against staging (or the live site). */
const dryDone = computed(() => run.value?.status === 'done')
/** The URL check runs after the import finishes: until its report is for this run. */
const checkingUrls = (which: 'staging' | 'live') => {
  const r = which === 'staging' ? run.value : commitRun.value
  const saved = which === 'staging' ? m.value?.urls_staging : m.value?.urls_live
  return r?.status === 'done' && saved?.run_id !== r.id
}
/** Unsupported blocks, shortcodes and HTML, each with the items that use it. */
const unsupported = computed(() => {
  const out = new Map<string, { kind: string; name: string; items: { title: string; url?: string }[] }>()
  for (const item of run.value?.report?.items ?? []) {
    for (const w of item.warnings ?? []) {
      if (!w.kind.startsWith('unsupported')) continue
      const key = `${w.kind}:${w.name ?? ''}`
      const e = out.get(key) ?? { kind: w.kind.replace('unsupported_', ''), name: w.name ?? '', items: [] }
      e.items.push({ title: item.title || `#${item.wp_id}`, url: item.old_path })
      out.set(key, e)
    }
  }
  return [...out.values()].sort((a, b) => b.items.length - a.items.length || a.name.localeCompare(b.name))
})
const otherWarnings = computed(() =>
  (run.value?.report?.items ?? []).filter((i) => i.warnings?.some((w) => !w.kind.startsWith('unsupported'))),
)

const urlReport = ref<'staging' | 'live'>('staging')
const urlOutcome = ref('')
const urlKind = ref('')
const urlQuery = ref('')
const urlOffset = ref(0)
const URL_PAGE = 50
const urls = ref<UrlPage | null>(null)
const loadingUrls = ref(false)
async function loadUrls() {
  if (!props.id) return
  loadingUrls.value = true
  try {
    urls.value = await api.migrationUrls(props.id, {
      report: urlReport.value,
      outcome: urlOutcome.value,
      kind: urlKind.value,
      q: urlQuery.value.trim(),
      offset: urlOffset.value,
      limit: URL_PAGE,
    })
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the URL report.'
  } finally {
    loadingUrls.value = false
  }
}
function filterUrls() {
  urlOffset.value = 0
  loadUrls()
}
function pageUrls(delta: number) {
  urlOffset.value = Math.max(0, urlOffset.value + delta * URL_PAGE)
  loadUrls()
}
/** Where a redirected URL ended up. */
const landed = (hops?: string[]) => hops?.at(-1)?.split(' → ').at(-1) ?? ''
const outcomeLabel: Record<string, string> = { ok: 'Same address', redirect: 'Redirects', missing: 'Missing', excluded: 'Left out' }

/** Cutover (E14-13): the commit into the live site, a job, polled while it runs. */
const commitRun = ref<ImportRun | null>(null)
const committing = ref(false)
const commitError = ref('')
const confirmCommit = ref(false)
const stepUp = useStepUp()
let commitTimer: ReturnType<typeof setTimeout> | null = null
const commitRunning = computed(() => commitRun.value?.status === 'queued' || commitRun.value?.status === 'running')
const commitPercent = computed(() => {
  const p = commitRun.value?.progress
  return p && p.total > 0 ? Math.min(100, Math.round((p.done / p.total) * 100)) : null
})
const canCommit = computed(() => dryDone.value && !m.value?.dry_run?.plan_changed && !dirty.value && errorCount.value === 0)
async function pollCommit(runId: string) {
  if (commitTimer) clearTimeout(commitTimer)
  try {
    const was = commitRun.value?.status
    commitRun.value = await api.getImport(runId)
    if (commitRun.value.status === 'done' && was !== 'done') announce('The import into the live site finished.')
    if (commitRun.value.status === 'failed' && was !== 'failed') announce('The import into the live site failed; it will be retried.')
    if (commitRunning.value || checkingUrls('live')) {
      if (checkingUrls('live') && props.id) m.value = await api.getMigration(props.id)
      commitTimer = setTimeout(() => pollCommit(runId), 1500)
    }
  } catch {
    commitTimer = setTimeout(() => pollCommit(runId), 3000)
  }
}
async function startCommit() {
  if (!props.id) return
  committing.value = true
  commitError.value = ''
  try {
    await stepUp.ensure()
    const { run_id } = await api.commitMigration(props.id)
    announce('Importing into the live site.')
    commitRun.value = { id: run_id, status: 'queued' }
    confirmCommit.value = false
    pollCommit(run_id)
  } catch (e) {
    commitError.value = e instanceof ApiError && e.code === 'dry_run_needed' ? e.message : stepUp.message(e, 'The import could not be started.')
  } finally {
    committing.value = false
  }
}
onBeforeUnmount(() => {
  if (commitTimer) clearTimeout(commitTimer)
})

/** Delta import (E14-14): a newer export, imported with the same plan. */
const deltaFile = ref<File | null>(null)
const deltaZip = ref<File | null>(null)
const startingDelta = ref(false)
const deltaError = ref('')
async function startDelta() {
  if (!props.id || !deltaFile.value) return
  startingDelta.value = true
  deltaError.value = ''
  try {
    await stepUp.ensure()
    const { run_id } = await api.deltaMigration(props.id, deltaFile.value, deltaZip.value)
    announce('Bringing over what changed.')
    commitRun.value = { id: run_id, status: 'queued' }
    deltaFile.value = null
    deltaZip.value = null
    pollCommit(run_id)
  } catch (e) {
    deltaError.value = e instanceof ApiError && e.fields?.wxr ? e.fields.wxr : stepUp.message(e, 'The delta import could not be started.')
  } finally {
    startingDelta.value = false
  }
}
/** The staging URL report arrives after the dry run: refresh until it's there. */
let urlTimer: ReturnType<typeof setTimeout> | null = null
watch(
  () => [step.value, run.value?.status, m.value?.urls_staging?.run_id] as const,
  () => {
    if (urlTimer) clearTimeout(urlTimer)
    if (step.value !== 'report' || !props.id) return
    if (checkingUrls('staging')) {
      urlTimer = setTimeout(async () => {
        if (props.id) m.value = await api.getMigration(props.id)
      }, 1500)
    } else if (dryDone.value) {
      loadUrls()
    }
  },
)
onBeforeUnmount(() => {
  if (urlTimer) clearTimeout(urlTimer)
})

const inv = computed(() => m.value?.inventory)
const published = (pt: string) => inv.value?.post_types[pt]?.by_status.publish ?? 0

/** What won't come over, shown first (docs/ux/migration-wizard.md). */
const cantBring = computed(() => {
  const i = inv.value
  if (!i || !plan.value) return []
  const out: string[] = []
  for (const [name, b] of Object.entries(i.blocks)) if (b.support === 'unsupported') out.push(`Block ${name}: ${b.uses} use${b.uses === 1 ? '' : 's'}, kept as HTML and listed in the report`)
  for (const [tag, s] of Object.entries(i.shortcodes)) if (s.support === 'unsupported') out.push(`Shortcode [${tag}]: ${s.uses} use${s.uses === 1 ? '' : 's'}, kept as text and listed in the report`)
  for (const [name, p] of Object.entries(i.plugins)) if (p.handling === 'reported') out.push(`${name}: its data isn't imported`)
  for (const r of plan.value.types) if (r.action === 'skip') out.push(`${r.from} (${r.affected}): ${r.reason ?? 'skipped'}`)
  const dq = i.data_quality
  for (const [role, to] of Object.entries(plan.value.users?.roles ?? {})) {
    const n = i.users?.by_role[role] ?? 0
    if (to === 'skip' && n) out.push(`${n} account(s) with the WordPress role ${role}: not imported unless you map the role`)
  }
  if (dq.refused_objects.length) out.push(`${dq.refused_objects.length} meta value(s) holding PHP objects, which are never unserialized`)
  if (dq.broken_serialized.length) out.push(`${dq.broken_serialized.length} serialized meta value(s) PHP itself can't read`)
  return out
})

const importedTypes = computed(() => (plan.value?.types ?? []).filter((r) => r.action === 'import'))
const fieldsOf = (pt: string) => (plan.value?.fields ?? []).filter((r) => r.post_type === pt)
const targetOf = (pt: string) => plan.value?.types.find((r) => r.from === pt)?.to ?? null
const fieldTargets = (pt: string) => {
  const t = targetOf(pt)
  return t ? (m.value?.targets.fields[t] ?? []) : []
}
const errorCount = computed(() => Object.keys(errors.value).length)

function extName(key: string): string {
  const s = key.toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^[_0-9]+|_+$/g, '')
  return s || 'field'
}

function touch() {
  dirty.value = true
}

function setTypeTarget(rule: TypeRule, value: string) {
  rule.action = value ? 'import' : 'skip'
  rule.to = value || null
  rule.origin = 'user'
  rule.needs_review = false
  touch()
}

function setFieldAction(rule: FieldRule, action: FieldRule['action']) {
  rule.action = action
  if (action === 'ext') rule.to = rule.to && /^[a-z][a-z0-9_]*$/.test(rule.to) ? rule.to : extName(rule.from)
  else if (action === 'field') rule.to = fieldTargets(rule.post_type)[0]?.name ?? ''
  else rule.to = null
  rule.origin = 'user'
  touch()
}

/** The plan's `urls.keep`: old-site paths that keep linking to the old host, one per line. */
const keepText = computed({
  get: () => (plan.value?.urls?.keep ?? []).join('\n'),
  set: (text: string) => {
    if (!plan.value) return
    plan.value.urls = { keep: text.split('\n').map((l) => l.trim()).filter(Boolean) }
    touch()
  },
})
const keepErrors = computed(() => Object.entries(errors.value).filter(([k]) => k.startsWith('urls.keep.')).map(([, v]) => v))

function setFieldTo(rule: FieldRule, to: string) {
  rule.to = to
  rule.origin = 'user'
  touch()
}

const pluginReported = computed(() => m.value?.plugins?.items.filter((i) => i.status === 'reported') ?? [])
const missingTypes = computed(() =>
  (m.value?.plugins?.missing_schemas ?? []).map((p) => p.replace(/^schemas\//, '').replace(/\.toml$/, '')),
)
const proposing = ref(false)

async function proposeTypes() {
  if (!props.id) return
  proposing.value = true
  try {
    const r = await api.proposeMigrationSchemas(props.id)
    announce(`Opened change request ${r.change_request} for the new types.`)
    await load(props.id)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not open the change request.'
  } finally {
    proposing.value = false
  }
}

async function load(id: string) {
  error.value = ''
  try {
    const r = await api.getMigration(id)
    m.value = r
    plan.value = structuredClone(r.plan)
    errors.value = Object.fromEntries(r.errors.map((e) => [e.path, e.message]))
    fetchHostsText.value = fetchHostsText.value || offloadHosts.value.join('\n')
    if (r.dry_run) {
      run.value = r.dry_run
      if (running.value) poll(r.dry_run.id)
    }
    if (r.commit) {
      commitRun.value = r.commit
      if (commitRunning.value || checkingUrls('live')) pollCommit(r.commit.id)
    }
    if (step.value === 'report' && dryDone.value && !checkingUrls('staging')) loadUrls()
    dirty.value = false
    previewType.value = previewType.value || importedTypes.value[0]?.from || ''
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the migration.'
  }
}

async function start() {
  if (!file.value) return
  error.value = ''
  starting.value = true
  try {
    const { id } = await api.startMigration(file.value, uploadsZip.value, usersFile.value)
    announce('Export read. Here is what it contains.')
    await router.push(`/migrate/${id}`)
  } catch (e) {
    error.value = e instanceof ApiError ? (e.fields?.wxr ?? e.message) : 'Could not read the export.'
  } finally {
    starting.value = false
  }
}

/** E14-15: no export access? Read the site over its REST API. */
const restUrl = ref('')
const restUser = ref('')
const restPassword = ref('')
const readingRest = ref(false)
const restErrors = ref<Record<string, string>>({})
async function startFromRest() {
  error.value = ''
  restErrors.value = {}
  readingRest.value = true
  try {
    const { id } = await api.startMigrationFromRest(restUrl.value.trim(), restUser.value.trim(), restPassword.value)
    restPassword.value = ''
    announce('Site read. Here is what it contains.')
    await router.push(`/migrate/${id}`)
  } catch (e) {
    if (e instanceof ApiError && e.fields) restErrors.value = e.fields
    else error.value = e instanceof ApiError ? e.message : 'Could not read the site.'
  } finally {
    readingRest.value = false
  }
}

async function save() {
  if (!props.id || !plan.value) return
  saving.value = true
  error.value = ''
  try {
    const r = await api.saveMigrationPlan(props.id, plan.value)
    plan.value = r.plan
    errors.value = {}
    dirty.value = false
    announce('Mapping plan saved.')
    if (previewItems.value) await preview()
  } catch (e) {
    if (e instanceof ApiError && e.fields) {
      errors.value = e.fields
      error.value = `The plan wasn't saved: ${Object.keys(e.fields).length} row(s) need fixing.`
    } else {
      error.value = e instanceof ApiError ? e.message : 'Could not save the plan.'
    }
  } finally {
    saving.value = false
  }
}

async function preview() {
  if (!props.id) return
  previewing.value = true
  try {
    const wpId = previewId.value.trim() ? Number(previewId.value) : undefined
    previewItems.value = await api.previewMigration(props.id, { postType: wpId === undefined ? previewType.value : undefined, wpId, limit: 5 })
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not preview the mapping.'
  } finally {
    previewing.value = false
  }
}

function show(v: unknown): string {
  return typeof v === 'string' ? v : JSON.stringify(v)
}

async function loadHistory() {
  try {
    history.value = await api.listMigrations()
  } catch {
    history.value = []
  }
}

watch(
  () => props.id,
  (id) => {
    m.value = null
    plan.value = null
    previewItems.value = null
    run.value = null
    commitRun.value = null
    urls.value = null
    stopPolling()
    if (id) load(id)
    else loadHistory()
  },
)
onMounted(() => (props.id ? load(props.id) : loadHistory()))
</script>

<template>
  <h1>Migrate from WordPress</h1>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

  <!-- ① Source -->
  <template v-if="!id">
    <form class="card stack" style="max-width: 720px" @submit.prevent="start">
      <p style="margin-top: 0">
        Nothing is imported yet: first we take stock of the export, then you decide where everything goes. In WordPress, use <strong>Tools → Export → All content</strong>.
      </p>
      <div class="field">
        <label for="mig-wxr">WordPress export file (.xml)</label>
        <input id="mig-wxr" type="file" accept=".xml,application/xml,text/xml" required @change="file = ($event.target as HTMLInputElement).files?.[0] ?? null" />
      </div>
      <div class="field">
        <label for="mig-uploads">Uploads folder as a .zip (optional)</label>
        <input id="mig-uploads" type="file" accept=".zip,application/zip" aria-describedby="mig-uploads-hint" @change="uploadsZip = ($event.target as HTMLInputElement).files?.[0] ?? null" />
        <p id="mig-uploads-hint" class="field__hint">A zip of <code>wp-content/uploads</code>, so the dry run can bring over your media.</p>
      </div>
      <div class="field">
        <label for="mig-users">Users with their passwords (optional)</label>
        <input id="mig-users" type="file" accept=".sql,.csv,text/csv,application/sql" aria-describedby="mig-users-hint" @change="usersFile = ($event.target as HTMLInputElement).files?.[0] ?? null" />
        <p id="mig-users-hint" class="field__hint">The export has no passwords. A database dump (<code>wp db export</code>) or a CSV (<code>user_login,user_email,user_pass,role</code>) lets people keep theirs.</p>
      </div>
      <div>
        <button type="submit" class="btn btn--primary" :disabled="starting || !file">{{ starting ? 'Reading the export…' : 'Take stock' }}</button>
      </div>
    </form>
    <form class="card stack" style="max-width: 720px" aria-labelledby="rest-h" @submit.prevent="startFromRest">
      <h2 id="rest-h" style="margin: 0">No access to the export screen?</h2>
      <p class="muted" style="margin: 0">
        Read the site over its REST API instead. In WordPress, an administrator creates an application password under <strong>Users → Profile → Application Passwords</strong>. It's used for this one read and not kept. Comments, menus and custom fields only come with an export.
      </p>
      <div class="field">
        <label for="rest-url">Site address</label>
        <input id="rest-url" v-model="restUrl" type="url" inputmode="url" placeholder="https://example.com" required :aria-invalid="!!restErrors.url" :aria-describedby="restErrors.url ? 'rest-url-err' : undefined" />
        <p v-if="restErrors.url" id="rest-url-err" class="field__error">{{ restErrors.url }}</p>
      </div>
      <div class="field">
        <label for="rest-user">Username</label>
        <input id="rest-user" v-model="restUser" type="text" autocomplete="off" required />
      </div>
      <div class="field">
        <label for="rest-password">Application password</label>
        <input id="rest-password" v-model="restPassword" type="password" autocomplete="off" required :aria-invalid="!!restErrors.app_password" :aria-describedby="restErrors.app_password ? 'rest-password-err' : undefined" />
        <p v-if="restErrors.app_password" id="rest-password-err" class="field__error">{{ restErrors.app_password }}</p>
      </div>
      <div><button type="submit" class="btn" :disabled="readingRest">{{ readingRest ? 'Reading the site…' : 'Read the site' }}</button></div>
    </form>
    <template v-if="history.length">
      <h2>Earlier migrations</h2>
      <table class="list">
        <thead>
          <tr><th scope="col">Started</th><th scope="col">Export</th><th scope="col">Site</th></tr>
        </thead>
        <tbody>
          <tr v-for="h in history" :key="h.id">
            <td><RouterLink :to="`/migrate/${h.id}`">{{ new Date(h.created_at).toLocaleString() }}</RouterLink></td>
            <td>{{ h.source }}</td>
            <td>{{ h.site_url }}</td>
          </tr>
        </tbody>
      </table>
    </template>
  </template>

  <template v-else>
    <p><RouterLink to="/migrate">← Start another migration</RouterLink></p>
    <div v-if="!m || !plan || !inv" class="muted">Loading…</div>
    <template v-else>
      <nav aria-label="Migration steps">
        <ol class="steps">
          <li class="steps__done">Source: {{ m.source }}</li>
          <li><a href="#" :aria-current="step === 'inventory' ? 'step' : undefined" @click.prevent="go('inventory')">Inventory</a></li>
          <li><a href="#" :aria-current="step === 'mapping' ? 'step' : undefined" @click.prevent="go('mapping')">Mapping</a></li>
          <li><a href="#" :aria-current="step === 'dry-run' ? 'step' : undefined" @click.prevent="go('dry-run')">Dry run</a></li>
          <li><a href="#" :aria-current="step === 'report' ? 'step' : undefined" @click.prevent="go('report')">Report</a></li>
          <li><a href="#" :aria-current="step === 'cutover' ? 'step' : undefined" @click.prevent="go('cutover')">Cutover</a></li>
        </ol>
      </nav>

      <!-- ② Inventory -->
      <template v-if="step === 'inventory'">
        <h2>What the export contains</h2>
        <p class="muted">{{ inv.source.title }} · {{ inv.source.site_url }}<template v-if="inv.source.wordpress_version"> · WordPress {{ inv.source.wordpress_version }}</template></p>
        <dl class="counts">
          <div><dt>Published posts</dt><dd>{{ published('post') }}</dd></div>
          <div><dt>Published pages</dt><dd>{{ published('page') }}</dd></div>
          <div><dt>Media</dt><dd>{{ inv.media.attachments }}</dd></div>
          <div><dt>Authors</dt><dd>{{ inv.authors }}</dd></div>
          <div><dt>Comments</dt><dd>{{ inv.comments.total }}</dd></div>
          <div><dt>Menus</dt><dd>{{ inv.features.menus }}</dd></div>
          <div v-if="inv.users"><dt>Accounts</dt><dd>{{ inv.users.total }}</dd></div>
        </dl>
        <p v-if="inv.users" class="muted">
          Password hashes: {{ Object.entries(inv.users.hash_formats).map(([f, n]) => `${n} ${f}`).join(', ') }}. They work here and become argon2id at each person's first login.
        </p>
        <p v-else class="muted">No users file: authors are created without passwords and have to reset them.</p>

        <section v-if="cantBring.length" class="alert alert--warning" aria-labelledby="cant-bring">
          <h3 id="cant-bring" style="margin-top: 0">What we can't bring over</h3>
          <ul>
            <li v-for="(c, i) in cantBring" :key="i">{{ c }}</li>
          </ul>
        </section>

        <h3>Content types</h3>
        <table class="list">
          <thead><tr><th scope="col">Post type</th><th scope="col">Items by status</th></tr></thead>
          <tbody>
            <tr v-for="(t, name) in inv.post_types" :key="name">
              <th scope="row">{{ name }}<span v-if="!t.builtin" class="muted"> (custom)</span></th>
              <td>{{ Object.entries(t.by_status).map(([s, n]) => `${n} ${s}`).join(', ') }}</td>
            </tr>
          </tbody>
        </table>

        <h3>Blocks</h3>
        <table class="list">
          <thead><tr><th scope="col">Block</th><th scope="col">Uses</th><th scope="col">Handled as</th></tr></thead>
          <tbody>
            <tr v-for="(b, name) in inv.blocks" :key="name">
              <th scope="row"><code>{{ name }}</code></th>
              <td>{{ b.uses }}<template v-if="b.empty_saved_html"> ({{ b.empty_saved_html }} with no saved HTML)</template></td>
              <td>{{ b.support.replace(/-/g, ' ') }}</td>
            </tr>
          </tbody>
        </table>

        <h3>Shortcodes</h3>
        <table class="list">
          <thead><tr><th scope="col">Shortcode</th><th scope="col">Uses</th><th scope="col">From</th><th scope="col">Handled as</th></tr></thead>
          <tbody>
            <tr v-for="(s, tag) in inv.shortcodes" :key="tag">
              <th scope="row"><code>[{{ tag }}]</code></th>
              <td>{{ s.uses }}</td>
              <td>{{ s.owner ?? 'unknown' }}</td>
              <td>{{ s.support.replace(/-/g, ' ') }}</td>
            </tr>
          </tbody>
        </table>

        <h3>Plugins the content refers to</h3>
        <table class="list">
          <thead><tr><th scope="col">Plugin</th><th scope="col">Evidence</th><th scope="col">Handling</th></tr></thead>
          <tbody>
            <tr v-for="(p, name) in inv.plugins" :key="name">
              <th scope="row">{{ name }}</th>
              <td>{{ p.evidence.join(', ') }}</td>
              <td>{{ p.handling === 'imported' ? 'Imported into native fields' : 'Listed in the report' }}</td>
            </tr>
          </tbody>
        </table>

        <section v-if="m.plugins" class="stack" aria-labelledby="plugins-h">
          <h3 id="plugins-h">What the plugins hold</h3>
          <p class="muted">Read from the database dump. Each item comes over, or is listed with the reason it can't.</p>
          <table class="list">
            <thead><tr><th scope="col">Plugin</th><th scope="col">Comes over</th><th scope="col">Listed</th></tr></thead>
            <tbody>
              <tr v-for="(c, name) in m.plugins.summary" :key="name">
                <th scope="row">{{ name }}</th>
                <td>{{ c.mapped ?? 0 }}</td>
                <td>{{ c.reported ?? 0 }}</td>
              </tr>
            </tbody>
          </table>
          <details v-if="pluginReported.length">
            <summary>What can't come over ({{ pluginReported.length }})</summary>
            <ul>
              <li v-for="(i, n) in pluginReported" :key="n"><strong>{{ i.plugin }}</strong>: {{ i.source }}. {{ i.detail }}</li>
            </ul>
          </details>
          <div v-if="m.plugins.missing_schemas.length" class="card stack">
            <p style="margin: 0">These types aren't on the site yet, so their items wait: {{ missingTypes.join(', ') }}.</p>
            <p v-if="m.plugins.change_request" style="margin: 0">
              Change request
              <RouterLink :to="`/changes/${m.plugins.change_request.id}`">{{ m.plugins.change_request.id }}</RouterLink>
              ({{ m.plugins.change_request.status }}) adds them. Once it's approved and released, they're mapped here.
            </p>
            <p v-else style="margin: 0">
              <button type="button" class="btn" :disabled="proposing" @click="proposeTypes">Add these types</button>
            </p>
          </div>
        </section>

        <p><button type="button" class="btn btn--primary" @click="go('mapping')">Next: mapping</button></p>
      </template>

      <!-- ④ Dry run -->
      <template v-else-if="step === 'dry-run'">
        <h2>Dry run into a staging site</h2>
        <p>The import runs into a separate staging copy with your saved plan. Your live site isn't touched.</p>
        <p v-if="!m.has_uploads && !fetchMedia" class="alert alert--warning">No uploads were provided: tick “Fetch media from the original site” to bring media over.</p>
        <p v-if="m.dry_run?.plan_changed && !running" class="alert alert--warning">The plan changed since the last dry run; the next one starts from an empty staging site.</p>
        <p v-if="errorCount" class="alert alert--warning">Fix the {{ errorCount }} row(s) in the mapping first.</p>
        <div class="toolbar-row">
          <button type="button" class="btn btn--primary" :disabled="startingRun || running || errorCount > 0" @click="startDryRun">{{ running ? 'Running…' : run ? 'Run again' : 'Start dry run' }}</button>
          <label class="check"><input v-model="resetStaging" type="checkbox" /> Start from an empty staging site</label>
        </div>
        <fieldset class="stack" style="max-width: 720px">
          <legend>Media</legend>
          <label class="check"><input v-model="fetchMedia" type="checkbox" /> Fetch media missing from the uploads copy from the original site</label>
          <div v-if="fetchMedia" class="field">
            <label for="fetch-hosts">Other hosts media may be fetched from (optional)</label>
            <textarea id="fetch-hosts" v-model="fetchHostsText" rows="2" spellcheck="false" aria-describedby="fetch-hosts-hint"></textarea>
            <p id="fetch-hosts-hint" class="field__hint">
              Media is only fetched from {{ inv.source.site_url }} and the hosts listed here, one per line.
              <template v-if="offloadHosts.length"> The export has media on {{ offloadHosts.join(', ') }}.</template>
            </p>
          </div>
        </fieldset>
        <template v-if="run">
          <div v-if="running" class="card" aria-busy="true">
            <p style="margin-top: 0"><strong>{{ run.status === 'queued' ? 'Waiting to start…' : 'Importing into staging…' }}</strong><template v-if="run.progress?.phase"> {{ run.progress.phase }}</template><template v-if="run.progress"> ({{ run.progress.done }} of {{ run.progress.total }})</template></p>
            <progress :value="runPercent ?? undefined" max="100" aria-label="Dry run progress">{{ runPercent ?? '' }}%</progress>
          </div>
          <p v-if="run.status === 'failed'" class="alert alert--error" role="alert"><strong>The dry run failed.</strong> {{ run.error ?? '' }}</p>
          <template v-if="run.status === 'done' && run.report">
            <p class="alert alert--success">Dry run finished.</p>
            <dl class="counts">
              <div v-for="(n, k) in run.report.counts" :key="k"><dt>{{ String(k).replace(/_/g, ' ') }}</dt><dd>{{ n }}</dd></div>
            </dl>
            <template v-if="run.report.media_failures?.length">
              <h3>Media that couldn't be imported ({{ run.report.media_failures.length }})</h3>
              <ul><li v-for="(f, i) in run.report.media_failures" :key="i"><code style="overflow-wrap: anywhere">{{ f.url }}</code>: {{ f.reason }}</li></ul>
            </template>
            <template v-if="run.report.skipped?.length">
              <h3>Not imported ({{ run.report.skipped.length }})</h3>
              <ul><li v-for="(sk, i) in run.report.skipped" :key="i">{{ sk.title || `#${sk.wp_id}` }}: {{ sk.reason }}</li></ul>
            </template>
            <p><button type="button" class="btn btn--primary" @click="go('report')">Next: report</button></p>
          </template>
        </template>
      </template>

      <!-- ⑤ Report -->
      <template v-else-if="step === 'report'">
        <h2>Report</h2>
        <p v-if="!dryDone" class="alert alert--warning">Run a dry run first: the report is about what it imported.</p>
        <template v-else-if="run?.report">
          <p v-if="m.dry_run?.plan_changed" class="alert alert--warning">The plan changed since this dry run. Run it again before importing.</p>
          <section aria-labelledby="unsupported-h">
            <h3 id="unsupported-h">Content that wasn't converted ({{ unsupported.length }})</h3>
            <p v-if="!unsupported.length" class="muted">Every block and shortcode was converted.</p>
            <template v-else>
              <p class="muted">Kept as HTML or text, so nothing is lost, but it won't behave as it did. Each is listed with the items that use it.</p>
              <table class="list">
                <thead><tr><th scope="col">What</th><th scope="col">Uses</th><th scope="col">Items</th></tr></thead>
                <tbody>
                  <tr v-for="u in unsupported" :key="`${u.kind}:${u.name}`">
                    <th scope="row"><code>{{ u.kind === 'shortcode' ? `[${u.name}]` : u.name || u.kind }}</code> <span class="muted">{{ u.kind }}</span></th>
                    <td>{{ u.items.length }}</td>
                    <td>
                      <details>
                        <summary>{{ u.items.slice(0, 2).map((i) => i.title).join(', ') }}<template v-if="u.items.length > 2">, …</template></summary>
                        <ul style="margin: 0.25rem 0 0; padding-left: 1.1rem">
                          <li v-for="(i, k) in u.items" :key="k">{{ i.title }}<span v-if="i.url" class="muted"> ({{ i.url }})</span></li>
                        </ul>
                      </details>
                    </td>
                  </tr>
                </tbody>
              </table>
            </template>
          </section>
          <section v-if="otherWarnings.length" aria-labelledby="notes-h">
            <h3 id="notes-h">Other notes ({{ otherWarnings.length }})</h3>
            <ul>
              <li v-for="item in otherWarnings" :key="`${item.wp_type}-${item.wp_id}`">
                {{ item.title || `#${item.wp_id}` }}: {{ item.warnings.filter((w) => !w.kind.startsWith('unsupported')).map((w) => w.message).join(' ') }}
              </li>
            </ul>
          </section>

          <section aria-labelledby="urls-h">
            <h3 id="urls-h">Every old URL</h3>
            <p v-if="checkingUrls('staging')" class="muted" aria-busy="true">Checking every old URL against staging…</p>
            <template v-else-if="m.urls_staging">
              <p class="muted">Each address the old site answered, requested from the staging site.</p>
              <dl class="counts">
                <div><dt>Old URLs</dt><dd>{{ m.urls_staging.summary.total }}</dd></div>
                <div><dt>Same address</dt><dd>{{ m.urls_staging.summary.ok }}</dd></div>
                <div><dt>Redirect</dt><dd>{{ m.urls_staging.summary.redirect }}</dd></div>
                <div><dt>Missing</dt><dd>{{ m.urls_staging.summary.missing }}</dd></div>
                <div><dt>Left out</dt><dd>{{ m.urls_staging.summary.excluded }}</dd></div>
              </dl>
              <p v-if="m.urls_staging.summary.missing === 0" class="alert alert--success">Every old URL answers here, directly or by redirect.</p>
              <p v-else class="alert alert--warning">{{ m.urls_staging.summary.missing }} old URL(s) would stop working. Filter by “Missing” to see them.</p>
              <form class="toolbar-row" role="search" aria-label="Filter old URLs" @submit.prevent="filterUrls">
                <div class="field field--inline">
                  <label for="url-outcome">Result</label>
                  <select id="url-outcome" v-model="urlOutcome" @change="filterUrls">
                    <option value="">All</option>
                    <option value="missing">Missing</option>
                    <option value="redirect">Redirects</option>
                    <option value="ok">Same address</option>
                    <option value="excluded">Left out</option>
                  </select>
                </div>
                <div class="field field--inline">
                  <label for="url-kind">Kind</label>
                  <select id="url-kind" v-model="urlKind" @change="filterUrls">
                    <option value="">All</option>
                    <option value="item">Posts and pages</option>
                    <option value="short">Short links (?p=)</option>
                    <option value="term">Categories and tags</option>
                    <option value="attachment">Attachment pages</option>
                    <option value="file">Files</option>
                    <option value="date">Date archives</option>
                    <option value="author">Authors</option>
                    <option value="feed">Feeds</option>
                    <option value="embed">Embeds</option>
                    <option value="site">Site</option>
                  </select>
                </div>
                <div class="field field--inline">
                  <label for="url-q">Contains</label>
                  <input id="url-q" v-model="urlQuery" type="search" />
                </div>
                <button type="submit" class="btn">Filter</button>
              </form>
              <p v-if="urls" class="muted" role="status">{{ urls.total }} matching<template v-if="urls.total > URL_PAGE">, showing {{ urlOffset + 1 }}–{{ Math.min(urlOffset + URL_PAGE, urls.total) }}</template>.</p>
              <table v-if="urls?.items.length" class="list" :aria-busy="loadingUrls">
                <thead><tr><th scope="col">Old URL</th><th scope="col">Result</th><th scope="col">Answers at</th></tr></thead>
                <tbody>
                  <tr v-for="u in urls.items" :key="u.url" :data-outcome="u.outcome">
                    <td><code style="overflow-wrap: anywhere">{{ u.url }}</code><div v-if="u.title" class="muted">{{ u.title }}</div></td>
                    <td><span class="badge" :class="{ 'badge--warning': u.outcome === 'missing' }">{{ outcomeLabel[u.outcome] }}</span><div v-if="u.outcome === 'missing'" class="muted">HTTP {{ u.status || 'no answer' }}</div></td>
                    <td>
                      <code v-if="u.outcome === 'redirect'" style="overflow-wrap: anywhere">{{ landed(u.redirects) }}</code>
                      <span v-else-if="u.note">{{ u.note }}</span>
                    </td>
                  </tr>
                </tbody>
              </table>
              <p v-if="urls && urls.total > URL_PAGE" class="toolbar-row">
                <button type="button" class="btn" :disabled="urlOffset === 0" @click="pageUrls(-1)">Previous</button>
                <button type="button" class="btn" :disabled="urlOffset + URL_PAGE >= urls.total" @click="pageUrls(1)">Next</button>
              </p>
            </template>
          </section>
          <p><button type="button" class="btn btn--primary" @click="go('cutover')">Next: import into the live site</button></p>
        </template>
      </template>

      <!-- ⑥ Cutover -->
      <template v-else-if="step === 'cutover'">
        <h2>Import into the live site</h2>
        <template v-if="!commitRun || commitRun.status === 'failed'">
          <p>The saved plan runs again, this time into this site. It runs as a background job: if the server restarts it picks up where it left off, and nothing is imported twice.</p>
          <p v-if="commitRun?.status === 'failed'" class="alert alert--error" role="alert"><strong>The import failed.</strong> {{ commitRun.error ?? '' }} What was imported is kept; starting it again continues.</p>
          <p v-if="!canCommit" class="alert alert--warning">
            <template v-if="!dryDone">Run a dry run first and check its report.</template>
            <template v-else>The plan changed since the dry run: run it again first.</template>
          </p>
          <form v-else class="card stack" style="max-width: 720px" @submit.prevent="startCommit">
            <label class="check"><input v-model="confirmCommit" type="checkbox" /> I've checked the report: import {{ m.source }} into this site</label>
            <div v-if="stepUp.needsPassword.value" class="field">
              <label for="commit-password">Your password</label>
              <input id="commit-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" aria-describedby="commit-password-hint" />
              <p id="commit-password-hint" class="field__hint">Importing into the live site needs your password again.</p>
            </div>
            <p v-if="commitError" class="field__error" role="alert">{{ commitError }}</p>
            <div><button type="submit" class="btn btn--primary" :disabled="committing || !confirmCommit">{{ committing ? 'Starting…' : 'Import into the live site' }}</button></div>
          </form>
        </template>
        <div v-else-if="commitRunning" class="card" aria-busy="true">
          <p style="margin-top: 0"><strong>{{ commitRun.status === 'queued' ? 'Waiting for a worker…' : 'Importing into the live site…' }}</strong><template v-if="commitRun.progress?.phase"> {{ commitRun.progress.phase }}</template><template v-if="commitRun.progress"> ({{ commitRun.progress.done }} of {{ commitRun.progress.total }})</template></p>
          <progress :value="commitPercent ?? undefined" max="100" aria-label="Import progress">{{ commitPercent ?? '' }}%</progress>
        </div>
        <template v-else>
          <p class="alert alert--success">Imported into the live site.</p>
          <dl v-if="commitRun.report" class="counts">
            <div v-for="(n, k) in commitRun.report.counts" :key="k"><dt>{{ String(k).replace(/_/g, ' ') }}</dt><dd>{{ n }}</dd></div>
          </dl>
          <template v-if="commitRun.report?.removed?.length">
            <h3>Deleted on the old site ({{ commitRun.report.removed.length }})</h3>
            <ul><li v-for="(r, i) in commitRun.report.removed" :key="i">{{ r.title || `#${r.wp_id}` }}: {{ r.reason }}</li></ul>
          </template>
          <p v-if="checkingUrls('live')" class="muted" aria-busy="true">Checking every old URL against the live site…</p>
          <p v-else-if="m.urls_live" :class="m.urls_live.summary.missing ? 'alert alert--warning' : 'alert alert--success'">
            {{ m.urls_live.summary.total }} old URLs checked on the live site: {{ m.urls_live.summary.ok + m.urls_live.summary.redirect }} answer, {{ m.urls_live.summary.missing }} missing, {{ m.urls_live.summary.excluded }} left out on purpose.
          </p>
          <h3>Cutover</h3>
          <ol class="stack">
            <li>Look over the live site: <a href="/" target="_blank" rel="noopener">open it</a>. Imported accounts sign in with their WordPress passwords.</li>
            <li>Keep the old WordPress site running at another address, such as <code>legacy.</code> plus your domain, for anything not moved yet and to switch back.</li>
            <li>Point your domain's DNS at this server. Switching back is pointing it at the old server again.</li>
            <li>Then compare the two from the command line: <code>cms import parity --old https://legacy.example.com --new https://example.com</code>.</li>
          </ol>
          <form class="card stack" style="max-width: 720px" aria-labelledby="delta-h" @submit.prevent="startDelta">
            <h3 id="delta-h" style="margin: 0">Bring over what changed</h3>
            <p class="muted" style="margin: 0">
              Export again from WordPress just before switching DNS. Changed posts and pages are updated (unless edited here since), new ones added, and ones deleted in WordPress move to the trash here. Unchanged items are left alone.
            </p>
            <div class="field">
              <label for="delta-wxr">Newer WordPress export (.xml)</label>
              <input id="delta-wxr" type="file" accept=".xml,application/xml,text/xml" @change="deltaFile = ($event.target as HTMLInputElement).files?.[0] ?? null" />
            </div>
            <div class="field">
              <label for="delta-uploads">New uploads as a .zip (optional)</label>
              <input id="delta-uploads" type="file" accept=".zip,application/zip" @change="deltaZip = ($event.target as HTMLInputElement).files?.[0] ?? null" />
            </div>
            <div v-if="stepUp.needsPassword.value" class="field">
              <label for="delta-password">Your password</label>
              <input id="delta-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" />
            </div>
            <p v-if="deltaError" class="field__error" role="alert">{{ deltaError }}</p>
            <div><button type="submit" class="btn" :disabled="startingDelta || !deltaFile">{{ startingDelta ? 'Starting…' : 'Bring over what changed' }}</button></div>
          </form>
        </template>
      </template>

      <!-- ③ Mapping -->
      <template v-else>
        <h2>Where everything goes</h2>
        <p v-if="errorCount" class="alert alert--warning">{{ errorCount }} row(s) need fixing before the plan can be used.</p>

        <h3>Content types</h3>
        <table class="list">
          <thead><tr><th scope="col">WordPress</th><th scope="col">Goes to</th><th scope="col">Notes</th></tr></thead>
          <tbody>
            <tr v-for="(r, i) in plan.types" :key="r.from">
              <th scope="row">{{ r.from }} <span class="muted">({{ r.affected }})</span></th>
              <td>
                <label :for="`type-${i}`" class="visually-hidden">Target for {{ r.from }}</label>
                <select :id="`type-${i}`" :value="r.action === 'import' ? r.to ?? '' : ''" :aria-describedby="errors[`types.${r.from}`] ? `type-${i}-err` : undefined" @change="setTypeTarget(r, ($event.target as HTMLSelectElement).value)">
                  <option value="">Skip</option>
                  <option v-for="t in m.targets.types" :key="t.id" :value="t.id">{{ t.label }} ({{ t.id }})</option>
                </select>
                <p v-if="errors[`types.${r.from}`]" :id="`type-${i}-err`" class="field__error">{{ errors[`types.${r.from}`] }}</p>
              </td>
              <td><span v-if="r.needs_review" class="badge badge--warning">Review</span> {{ r.action === 'skip' ? r.reason : '' }}</td>
            </tr>
          </tbody>
        </table>

        <h3>Taxonomies</h3>
        <table class="list">
          <thead><tr><th scope="col">WordPress</th><th scope="col">Goes to</th></tr></thead>
          <tbody>
            <tr v-for="(r, i) in plan.taxonomies" :key="r.from">
              <th scope="row">{{ r.from }} <span class="muted">({{ r.affected }} terms)</span></th>
              <td>
                <label :for="`tax-${i}`" class="visually-hidden">Target for {{ r.from }}</label>
                <select :id="`tax-${i}`" :value="r.action === 'import' ? r.to ?? '' : ''" @change="setTypeTarget(r, ($event.target as HTMLSelectElement).value)">
                  <option value="">Skip</option>
                  <option v-for="t in m.targets.taxonomies" :key="t.id" :value="t.id">{{ t.label }} ({{ t.id }})</option>
                </select>
                <p v-if="errors[`taxonomies.${r.from}`]" class="field__error">{{ errors[`taxonomies.${r.from}`] }}</p>
              </td>
            </tr>
          </tbody>
        </table>

        <p v-if="importedTypes.length" id="ext-note" class="muted">
          Extra data is stored with each item for themes and modules to read, but the admin doesn't show or edit it.
          Set fields holding personal data, such as an attendee's email, to Skip.
        </p>
        <template v-for="t in importedTypes" :key="t.from">
          <h3>Fields of {{ t.from }} → {{ t.to }}</h3>
          <p v-if="!fieldsOf(t.from).length" class="muted">No custom fields.</p>
          <table v-else class="list">
            <thead><tr><th scope="col">Meta key</th><th scope="col">Values</th><th scope="col">Action</th><th scope="col">Into</th></tr></thead>
            <tbody>
              <tr v-for="r in fieldsOf(t.from)" :key="r.from" :data-key="r.from">
                <th scope="row">
                  <code>{{ r.from }}</code>
                  <span v-if="inv.fields[t.from]?.[r.from]?.owner" class="muted"> · {{ inv.fields[t.from][r.from].owner }}</span>
                </th>
                <td>
                  {{ r.kind }}, {{ r.affected }} row{{ r.affected === 1 ? '' : 's' }}
                  <div v-if="inv.fields[t.from]?.[r.from]?.sample" class="muted"><code style="overflow-wrap: anywhere">{{ inv.fields[t.from][r.from].sample }}</code></div>
                </td>
                <td>
                  <span v-if="r.action === 'importer'">Set by the importer</span>
                  <template v-else>
                    <label :for="`act-${t.from}-${r.from}`" class="visually-hidden">Action for {{ r.from }}</label>
                    <select :id="`act-${t.from}-${r.from}`" :value="r.action" @change="setFieldAction(r, ($event.target as HTMLSelectElement).value as FieldRule['action'])">
                      <option value="ext">Keep as extra data</option>
                      <option value="field" :disabled="!fieldTargets(t.from).length">Into a field</option>
                      <option value="skip">Skip</option>
                    </select>
                  </template>
                </td>
                <td>
                  <span v-if="r.action === 'importer'"><code>{{ r.to }}</code></span>
                  <span v-else-if="r.action === 'skip'" class="muted">{{ r.reason ?? 'Not imported' }}</span>
                  <template v-else-if="r.action === 'field'">
                    <label :for="`to-${t.from}-${r.from}`" class="visually-hidden">Field for {{ r.from }}</label>
                    <select :id="`to-${t.from}-${r.from}`" :value="r.to ?? ''" @change="setFieldTo(r, ($event.target as HTMLSelectElement).value)">
                      <option v-for="f in fieldTargets(t.from)" :key="f.name" :value="f.name">{{ f.name }} ({{ f.type }})</option>
                    </select>
                  </template>
                  <template v-else>
                    <label :for="`to-${t.from}-${r.from}`" class="visually-hidden">Name for {{ r.from }} in extra data</label>
                    <input :id="`to-${t.from}-${r.from}`" :value="r.to ?? ''" spellcheck="false" :aria-describedby="errors[`fields.${t.from}.${r.from}`] ? `err-${t.from}-${r.from}` : undefined" @input="setFieldTo(r, ($event.target as HTMLInputElement).value)" />
                  </template>
                  <p v-if="errors[`fields.${t.from}.${r.from}`]" :id="`err-${t.from}-${r.from}`" class="field__error">{{ errors[`fields.${t.from}.${r.from}`] }}</p>
                </td>
              </tr>
            </tbody>
          </table>
        </template>

        <template v-if="inv.users && plan.users">
          <h3>Accounts</h3>
          <table class="list">
            <thead><tr><th scope="col">WordPress role</th><th scope="col">Becomes</th></tr></thead>
            <tbody>
              <tr v-for="(n, role) in inv.users.by_role" :key="role">
                <th scope="row">{{ role }} <span class="muted">({{ n }})</span></th>
                <td>
                  <label :for="`role-${role}`" class="visually-hidden">Role for {{ role }}</label>
                  <select :id="`role-${role}`" :value="plan.users.roles[role] ?? 'skip'" @change="plan.users.roles[role] = ($event.target as HTMLSelectElement).value; touch()">
                    <option value="admin">Admin</option>
                    <option value="editor">Editor</option>
                    <option value="author">Author</option>
                    <option value="skip">Don't import</option>
                  </select>
                  <p v-if="errors[`users.roles.${role}`]" class="field__error">{{ errors[`users.roles.${role}`] }}</p>
                </td>
              </tr>
            </tbody>
          </table>
          <label class="check"><input v-model="plan.users.reset_email" type="checkbox" @change="touch()" /> Email a password-reset link to accounts without a usable password</label>
        </template>

        <h3>Links to the old site</h3>
        <div class="field" style="max-width: 720px">
          <label for="keep-paths">Paths that stay on the old site (optional)</label>
          <textarea id="keep-paths" v-model="keepText" rows="3" spellcheck="false" aria-describedby="keep-paths-hint" :aria-invalid="keepErrors.length > 0 || undefined"></textarea>
          <p id="keep-paths-hint" class="field__hint">Every link to {{ inv.source.site_url }} is pointed at this site, except under these paths (one per line, like <code>/shop/</code>), for parts the old site keeps serving.</p>
          <p v-for="(e, i) in keepErrors" :key="i" class="field__error">{{ e }}</p>
        </div>

        <p class="toolbar-row">
          <button type="button" class="btn btn--primary" :disabled="saving || !dirty" @click="save">{{ saving ? 'Saving…' : 'Save plan' }}</button>
          <span v-if="dirty" class="muted">Unsaved changes</span>
          <button type="button" class="btn" :disabled="dirty" @click="go('dry-run')">Next: dry run</button>
        </p>

        <section class="card stack" aria-labelledby="preview-h">
          <h3 id="preview-h" style="margin-top: 0">Preview</h3>
          <p class="muted" style="margin: 0">Items mapped by the saved plan, exactly as the dry run will map them.</p>
          <div class="toolbar-row">
            <div class="field field--inline">
              <label for="prev-type">Post type</label>
              <select id="prev-type" v-model="previewType">
                <option v-for="t in plan.types" :key="t.from" :value="t.from">{{ t.from }}</option>
              </select>
            </div>
            <div class="field field--inline">
              <label for="prev-id">or WordPress id</label>
              <input id="prev-id" v-model="previewId" inputmode="numeric" size="6" />
            </div>
            <button type="button" class="btn" :disabled="previewing" @click="preview">{{ previewing ? 'Mapping…' : 'Preview' }}</button>
          </div>
          <p v-if="previewItems && !previewItems.length" class="muted">No matching items.</p>
          <article v-for="it in previewItems ?? []" :key="it.wp_id" class="node-box" :data-wp-id="it.wp_id">
            <h4 style="margin: 0">{{ it.title || `#${it.wp_id}` }} <span class="muted">({{ it.wp_type }} #{{ it.wp_id }} → {{ it.target ?? 'skipped' }})</span></h4>
            <p v-if="it.skipped" class="muted">{{ it.skipped }}</p>
            <dl v-if="Object.keys(it.fields).length" class="preview-dl">
              <template v-for="(v, k) in it.fields" :key="k"><dt>{{ k }}</dt><dd><code>{{ show(v) }}</code></dd></template>
            </dl>
            <dl v-if="Object.keys(it.ext).length" class="preview-dl">
              <template v-for="(v, k) in it.ext" :key="k"><dt>ext.{{ k }}</dt><dd><code>{{ show(v) }}</code></dd></template>
            </dl>
            <ul v-if="Object.keys(it.problems).length">
              <li v-for="(msg, k) in it.problems" :key="k"><code>{{ k }}</code>: {{ msg }}</li>
            </ul>
          </article>
        </section>
      </template>
    </template>
  </template>
</template>
