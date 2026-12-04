<script setup lang="ts">
// E07-08: site settings, the site address (E04-13 domain change), permalinks
// (E04-10) and each module's settings. Admins only.
import { computed, onMounted, reactive, ref } from 'vue'
import { api, ApiError, type ObjectSummary } from '../api'
import ModuleSettingsCard from '../components/ModuleSettingsCard.vue'
import { siteApi, type DomainChange, type SettingsDoc } from '../siteApi'
import { announce, store } from '../store'
import { useStepUp } from '../stepUp'

const doc = ref<SettingsDoc | null>(null)
const error = ref('')
const isAdmin = computed(() => store.user?.role === 'admin')

const site = reactive({ title: '', tagline: '', timezone: 'UTC', locale: 'en', registration: false })
const siteErrors = ref<Record<string, string>>({})
const siteError = ref('')
const savingSite = ref(false)

// Reading: what `/` shows (E14-12; WordPress's static front page).
const reading = reactive({ front_page: '', posts_page: '' })
const pages = ref<ObjectSummary[]>([])
const readingErrors = ref<Record<string, string>>({})
const readingError = ref('')
const savingReading = ref(false)

const permalinks = reactive<Record<string, string>>({})
const custom = reactive<Record<string, string>>({})
const linksError = ref('')
const savingLinks = ref(false)
const linksResult = ref('')

const changes = ref<DomainChange[]>([])
const oldAddress = ref('')
const domainError = ref('')
const startingDomain = ref(false)
const stepUp = useStepUp()

/** Time zones the browser knows, for the picker's suggestions. */
const zones: string[] = (() => {
  const intl = Intl as unknown as { supportedValuesOf?: (k: string) => string[] }
  try {
    return intl.supportedValuesOf ? ['UTC', ...intl.supportedValuesOf('timeZone')] : ['UTC']
  } catch {
    return ['UTC']
  }
})()

function fill(d: SettingsDoc) {
  doc.value = d
  Object.assign(site, {
    title: d.site.title,
    tagline: d.site.tagline,
    timezone: d.site.timezone,
    locale: d.site.locale,
    registration: d.site.registration,
  })
  Object.assign(reading, { front_page: d.site.front_page ?? '', posts_page: d.site.posts_page ?? '' })
  for (const p of d.permalinks) {
    const preset = d.permalink_presets.some((x) => x.pattern === p.pattern) || p.pattern === p.default
    permalinks[p.type] = preset ? p.pattern : 'custom'
    custom[p.type] = p.pattern
  }
}

async function load() {
  error.value = ''
  try {
    fill(await siteApi.settings())
    changes.value = await siteApi.domainChanges()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Settings could not be loaded.'
  }
  try {
    pages.value = (await api.listObjects('core.page', { status: 'published', limit: 100 })).items
  } catch {
    pages.value = []
  }
}

/** Published pages, plus a chosen page that isn't among them (so it still shows). */
function pageOptions(chosen: string): { id: string; title: string }[] {
  const list = pages.value.map((p) => ({ id: p.id, title: p.title || 'Untitled' }))
  if (chosen && !list.some((p) => p.id === chosen)) list.unshift({ id: chosen, title: 'The current page' })
  return list
}

async function saveReading() {
  savingReading.value = true
  readingError.value = ''
  readingErrors.value = {}
  try {
    const front = reading.front_page || null
    fill(await siteApi.updateSettings({ site: { front_page: front, posts_page: front ? reading.posts_page || null : null } }))
    announce('Reading settings saved.')
  } catch (e) {
    if (e instanceof ApiError && e.fields) readingErrors.value = e.fields
    readingError.value = e instanceof ApiError ? e.message : 'The reading settings could not be saved.'
  } finally {
    savingReading.value = false
  }
}

async function saveSite() {
  savingSite.value = true
  siteError.value = ''
  siteErrors.value = {}
  try {
    fill(await siteApi.updateSettings({ site: { ...site } }))
    announce('Site settings saved.')
  } catch (e) {
    if (e instanceof ApiError && e.fields) siteErrors.value = e.fields
    siteError.value = e instanceof ApiError ? e.message : 'The settings could not be saved.'
  } finally {
    savingSite.value = false
  }
}

async function saveLinks() {
  if (!doc.value) return
  savingLinks.value = true
  linksError.value = ''
  linksResult.value = ''
  const patch: Record<string, string | null> = {}
  for (const p of doc.value.permalinks.filter((x) => x.editable)) {
    const chosen = permalinks[p.type] === 'custom' ? (custom[p.type] ?? '').trim() : permalinks[p.type]!
    if (chosen !== p.pattern) patch[p.type] = chosen === p.default ? null : chosen
  }
  if (!Object.keys(patch).length) {
    savingLinks.value = false
    linksResult.value = 'Nothing to change.'
    return
  }
  try {
    const d = await siteApi.updateSettings({ permalinks: patch })
    fill(d)
    linksResult.value = `Saved. ${d.rerouted ?? 0} item${d.rerouted === 1 ? '' : 's'} moved; their old public addresses redirect.`
    announce(linksResult.value)
  } catch (e) {
    linksError.value = e instanceof ApiError ? (e.fields?.permalinks ?? e.message) : 'Permalinks could not be saved.'
  } finally {
    savingLinks.value = false
  }
}

async function startDomainChange() {
  startingDomain.value = true
  domainError.value = ''
  try {
    await stepUp.ensure()
    await siteApi.startDomainChange(oldAddress.value.trim())
    oldAddress.value = ''
    announce('The address change has started.')
    await load()
  } catch (e) {
    domainError.value = stepUp.message(e, 'The address change could not be started.')
  } finally {
    startingDomain.value = false
  }
}

function when(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : '—'
}

onMounted(() => {
  if (isAdmin.value) load()
})
</script>

<template>
  <div class="page-head">
    <h1>Settings</h1>
  </div>
  <p v-if="!isAdmin" class="muted">Only admins can change site settings.</p>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>

  <template v-if="doc">
    <section class="card stack" aria-labelledby="site-heading">
      <h2 id="site-heading">Site</h2>
      <form class="stack" @submit.prevent="saveSite">
        <div class="field">
          <label for="site-title">Site title</label>
          <input id="site-title" v-model="site.title" type="text" maxlength="200" required :aria-invalid="!!siteErrors.title" />
          <p v-if="siteErrors.title" class="field__error">{{ siteErrors.title }}</p>
        </div>
        <div class="field">
          <label for="site-tagline">Tagline</label>
          <input id="site-tagline" v-model="site.tagline" type="text" maxlength="300" />
        </div>
        <div class="field">
          <label for="site-timezone">Time zone</label>
          <input id="site-timezone" v-model="site.timezone" type="text" list="site-timezones" autocomplete="off" aria-describedby="site-timezone-hint" :aria-invalid="!!siteErrors.timezone" />
          <datalist id="site-timezones">
            <option v-for="z in zones" :key="z" :value="z" />
          </datalist>
          <p id="site-timezone-hint" class="field__hint">For example Europe/London or Australia/Sydney.</p>
          <p v-if="siteErrors.timezone" class="field__error">{{ siteErrors.timezone }}</p>
        </div>
        <div class="field">
          <label for="site-locale">Language</label>
          <input id="site-locale" v-model="site.locale" type="text" maxlength="20" aria-describedby="site-locale-hint" :aria-invalid="!!siteErrors.locale" />
          <p id="site-locale-hint" class="field__hint">A language tag, such as en or en-AU.</p>
          <p v-if="siteErrors.locale" class="field__error">{{ siteErrors.locale }}</p>
        </div>
        <div class="field">
          <input id="site-registration" v-model="site.registration" type="checkbox" aria-describedby="site-registration-hint" />
          <label for="site-registration">Anyone can register</label>
          <p id="site-registration-hint" class="field__hint">New accounts are subscribers and must confirm their email address.</p>
        </div>
        <p v-if="siteError" class="field__error" role="alert">{{ siteError }}</p>
        <div><button type="submit" class="btn btn--primary" :disabled="savingSite">{{ savingSite ? 'Saving…' : 'Save site settings' }}</button></div>
      </form>
    </section>

    <section class="card stack" aria-labelledby="address-heading">
      <h2 id="address-heading">Site address</h2>
      <p>
        The site is at <strong>{{ doc.site.url }}</strong>. The address comes from the server’s configuration
        (<code>CMS_BASE_URL</code>).
      </p>
      <p class="muted">
        Moved the site? Point <code>CMS_BASE_URL</code> at the new address and restart, then enter the old address here. Links to it in your
        content are rewritten, and the old address redirects to the new one.
      </p>
      <form class="stack" @submit.prevent="startDomainChange">
        <div class="field">
          <label for="domain-old">Old address</label>
          <input id="domain-old" v-model="oldAddress" type="url" placeholder="https://old.example" required />
        </div>
        <div v-if="stepUp.needsPassword.value" class="field">
          <label for="domain-password">Your password</label>
          <input id="domain-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" aria-describedby="domain-password-hint" />
          <p id="domain-password-hint" class="field__hint">Rewriting every item’s links needs your password again.</p>
        </div>
        <p v-if="domainError" class="field__error" role="alert">{{ domainError }}</p>
        <div><button type="submit" class="btn" :disabled="startingDomain">{{ startingDomain ? 'Starting…' : 'Move from the old address' }}</button></div>
      </form>
      <table v-if="changes.length" class="list">
        <caption class="visually-hidden">Address changes</caption>
        <thead>
          <tr>
            <th scope="col">From</th>
            <th scope="col">To</th>
            <th scope="col">Status</th>
            <th scope="col">Items scanned</th>
            <th scope="col">Links rewritten</th>
            <th scope="col">Started</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="c in changes" :key="c.id">
            <td>{{ c.old_host }}</td>
            <td>{{ c.new_base }}</td>
            <td>{{ c.status }}</td>
            <td>{{ c.items_scanned }}</td>
            <td>{{ c.links_rewritten }}</td>
            <td>{{ when(c.created_at) }}</td>
          </tr>
        </tbody>
      </table>
    </section>

    <section class="card stack" aria-labelledby="permalinks-heading">
      <h2 id="permalinks-heading">Permalinks</h2>
      <p class="muted">How addresses are built. Changing a pattern moves existing items; their old public addresses redirect (301).</p>
      <form class="stack" @submit.prevent="saveLinks">
        <template v-for="p in doc.permalinks" :key="p.type">
          <fieldset v-if="p.editable" class="field permalink">
            <legend>{{ p.label }}</legend>
            <div v-for="preset in doc.permalink_presets" :key="preset.pattern">
              <input :id="`pl-${p.type}-${preset.pattern}`" v-model="permalinks[p.type]" type="radio" :name="`pl-${p.type}`" :value="preset.pattern" />
              <label :for="`pl-${p.type}-${preset.pattern}`">{{ preset.label }} <code>{{ preset.pattern }}</code></label>
            </div>
            <div v-if="!doc.permalink_presets.some((x) => x.pattern === p.default)">
              <input :id="`pl-${p.type}-default`" v-model="permalinks[p.type]" type="radio" :name="`pl-${p.type}`" :value="p.default" />
              <label :for="`pl-${p.type}-default`">Default <code>{{ p.default }}</code></label>
            </div>
            <div>
              <input :id="`pl-${p.type}-custom`" v-model="permalinks[p.type]" type="radio" :name="`pl-${p.type}`" value="custom" />
              <label :for="`pl-${p.type}-custom`">Custom</label>
            </div>
            <div v-if="permalinks[p.type] === 'custom'" class="field">
              <label :for="`pl-${p.type}-pattern`">Custom pattern for {{ p.label }}</label>
              <input :id="`pl-${p.type}-pattern`" v-model="custom[p.type]" type="text" :aria-describedby="`pl-${p.type}-hint`" />
              <p :id="`pl-${p.type}-hint`" class="field__hint">Use {yyyy}, {mm}, {dd} and {slug}, for example /blog/{slug}.</p>
            </div>
          </fieldset>
          <p v-else class="muted">{{ p.label }} use their place in the page tree (<code>{{ p.pattern }}</code>).</p>
        </template>
        <p v-if="linksError" class="field__error" role="alert">{{ linksError }}</p>
        <p v-if="linksResult" class="alert alert--success" role="status">{{ linksResult }}</p>
        <div><button type="submit" class="btn" :disabled="savingLinks">{{ savingLinks ? 'Saving…' : 'Save permalinks' }}</button></div>
      </form>
    </section>

    <section class="card stack" aria-labelledby="reading-heading">
      <h2 id="reading-heading">Reading</h2>
      <form class="stack" @submit.prevent="saveReading">
        <div class="field">
          <label for="reading-front">Home page shows</label>
          <select id="reading-front" v-model="reading.front_page" aria-describedby="reading-front-hint" :aria-invalid="!!readingErrors.front_page">
            <option value="">The latest posts</option>
            <option v-for="p in pageOptions(reading.front_page)" :key="p.id" :value="p.id">{{ p.title }}</option>
          </select>
          <p id="reading-front-hint" class="field__hint">Or a published page. Its own address then redirects to the home page.</p>
          <p v-if="readingErrors.front_page" class="field__error">{{ readingErrors.front_page }}</p>
        </div>
        <div v-if="reading.front_page" class="field">
          <label for="reading-posts">Posts page</label>
          <select id="reading-posts" v-model="reading.posts_page" aria-describedby="reading-posts-hint" :aria-invalid="!!readingErrors.posts_page">
            <option value="">None</option>
            <option v-for="p in pageOptions(reading.posts_page).filter((p) => p.id !== reading.front_page)" :key="p.id" :value="p.id">{{ p.title }}</option>
          </select>
          <p id="reading-posts-hint" class="field__hint">The latest posts are listed at this page's address.</p>
          <p v-if="readingErrors.posts_page" class="field__error">{{ readingErrors.posts_page }}</p>
        </div>
        <p v-if="readingError" class="field__error" role="alert">{{ readingError }}</p>
        <div><button type="submit" class="btn" :disabled="savingReading">{{ savingReading ? 'Saving…' : 'Save reading settings' }}</button></div>
      </form>
    </section>

    <section class="stack" aria-labelledby="modules-heading">
      <h2 id="modules-heading">Modules</h2>
      <p v-if="!doc.modules.length" class="muted">No module has settings.</p>
      <ModuleSettingsCard v-for="m in doc.modules" :key="m.id" :form="m" />
    </section>
  </template>
</template>

<style scoped>
fieldset {
  border: 0;
  padding: 0;
  margin: 0;
}
legend {
  font-weight: 600;
}
.permalink code {
  font-size: 0.85em;
}
</style>
