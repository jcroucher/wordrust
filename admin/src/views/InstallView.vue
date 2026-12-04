<script setup lang="ts">
// E07-09: the install wizard. Site → Admin → Theme → AI provider (optional)
// → Key backup → Done. Runs only on an empty install; the server refuses
// otherwise and this screen explains why.
import { computed, nextTick, onMounted, reactive, ref } from 'vue'
import { RouterLink } from 'vue-router'
import { ApiError, setCsrfToken } from '../api'
import { siteApi, type InstallDone, type InstallInfo, type InstallKey } from '../siteApi'
import { announce, loadTypes, store } from '../store'

const STEPS = ['Site', 'Admin', 'Theme', 'AI provider', 'Key backup', 'Done'] as const
const step = ref(0)
const info = ref<InstallInfo | null>(null)
const loadError = ref('')

const code = ref('')
const site = reactive({ title: '', tagline: '', timezone: 'UTC', locale: 'en' })
const admin = reactive({ email: '', name: '', password: '', confirm: '' })
const theme = ref('')
const provider = ref('none')
const key = ref<InstallKey | null>(null)
const saved = ref(false)

const errors = ref<Record<string, string>>({})
const error = ref('')
const busy = ref(false)
const done = ref<InstallDone | null>(null)

/** Which step owns each server field error. */
const FIELD_STEP: Record<string, number> = { code: 0, title: 0, tagline: 0, timezone: 0, locale: 0, email: 1, name: 1, password: 1, theme: 2, provider: 3 }

const PROVIDERS: Record<string, string> = {
  none: 'Skip for now: the site works fully without AI',
  anthropic: 'Anthropic (Claude)',
  openai: 'OpenAI',
  'openai-compatible': 'Another OpenAI-compatible service',
}

const keyFile = computed(() =>
  key.value && typeof URL.createObjectURL === 'function' ? URL.createObjectURL(new Blob([`${key.value.key}\n`], { type: 'text/plain' })) : '',
)

onMounted(async () => {
  try {
    info.value = await siteApi.installInfo()
    if (info.value.site) Object.assign(site, { title: info.value.site.title, timezone: info.value.site.timezone, locale: info.value.site.locale })
    theme.value = info.value.themes?.find((t) => t.active)?.id ?? info.value.themes?.[0]?.id ?? ''
  } catch (e) {
    loadError.value = e instanceof ApiError ? e.message : 'Could not reach the server.'
  }
})

async function focusHeading() {
  await nextTick()
  const h = document.querySelector<HTMLElement>('#wizard-step-heading')
  h?.focus()
}

function go(to: number) {
  error.value = ''
  step.value = to
  focusHeading()
}

function next() {
  errors.value = {}
  if (step.value === 0) {
    if (!code.value.trim()) errors.value.code = 'Enter the setup code.'
    if (!site.title.trim()) errors.value.title = 'Give the site a title.'
  }
  if (step.value === 1) {
    if (!admin.email.includes('@')) errors.value.email = 'Enter a valid email address.'
    if (admin.password.length < 10) errors.value.password = 'Use at least 10 characters.'
    else if (admin.password !== admin.confirm) errors.value.confirm = 'The passwords don’t match.'
  }
  if (Object.keys(errors.value).length) {
    error.value = 'Check the highlighted fields.'
    return
  }
  go(step.value + 1)
}

async function showKey() {
  busy.value = true
  error.value = ''
  try {
    key.value = await siteApi.installKey(code.value.trim())
  } catch (e) {
    handle(e)
  } finally {
    busy.value = false
  }
}

function handle(e: unknown) {
  if (e instanceof ApiError && e.fields && Object.keys(e.fields).length) {
    errors.value = e.fields
    const first = Math.min(...Object.keys(e.fields).map((f) => FIELD_STEP[f] ?? step.value))
    if (first !== step.value) go(first)
    error.value = Object.values(e.fields).join(' ')
    return
  }
  error.value = e instanceof ApiError ? e.message : 'Could not reach the server.'
}

async function finish() {
  if (!key.value || !saved.value) return
  busy.value = true
  error.value = ''
  try {
    const r = await siteApi.completeInstall({
      code: code.value.trim(),
      site: { ...site },
      admin: { email: admin.email.trim(), name: admin.name.trim(), password: admin.password },
      theme: theme.value || null,
      ai: { provider: provider.value },
      key_backup: { acknowledged: saved.value, fingerprint: key.value.fingerprint },
    })
    done.value = r
    setCsrfToken(r.csrf_token)
    store.user = r.user
    store.checked = true
    await loadTypes()
    admin.password = ''
    admin.confirm = ''
    key.value = null
    announce('Your site is ready.')
    go(5)
  } catch (e) {
    handle(e)
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="wizard">
    <div class="card wizard__card stack">
      <p class="muted wizard__brand">wordrust</p>
      <div v-if="loadError" class="alert alert--error" role="alert">{{ loadError }}</div>

      <template v-if="info && info.status !== 'fresh'">
        <h1>{{ info.status === 'installed' ? 'This site is already set up' : 'The install wizard can’t run here' }}</h1>
        <p class="alert" :class="info.status === 'installed' ? 'alert--success' : 'alert--warning'" role="alert">{{ info.message }}</p>
        <p><RouterLink to="/login">Go to the login page</RouterLink></p>
      </template>

      <template v-else-if="info">
        <h1>Set up your site</h1>
        <nav aria-label="Setup steps">
          <ol class="wizard__steps">
            <li v-for="(name, i) in STEPS" :key="name" :aria-current="i === step ? 'step' : undefined" :class="{ done: i < step, current: i === step }">
              {{ name }}
            </li>
          </ol>
        </nav>
        <h2 id="wizard-step-heading" tabindex="-1">Step {{ step + 1 }} of {{ STEPS.length }}: {{ STEPS[step] }}</h2>
        <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

        <form v-if="step === 0" class="stack" novalidate @submit.prevent="next">
          <div class="field">
            <label for="wiz-code">Setup code</label>
            <input id="wiz-code" v-model="code" type="text" autocomplete="off" spellcheck="false" aria-describedby="wiz-code-hint" :aria-invalid="!!errors.code" required />
            <p id="wiz-code-hint" class="field__hint">Printed in the server log when it started, and saved in <code>data/secrets/install.token</code>.</p>
            <p v-if="errors.code" class="field__error">{{ errors.code }}</p>
          </div>
          <p class="muted">The site’s address is <strong>{{ info.site?.url }}</strong> (set by <code>CMS_BASE_URL</code>).</p>
          <div class="field">
            <label for="wiz-title">Site title</label>
            <input id="wiz-title" v-model="site.title" type="text" maxlength="200" required :aria-invalid="!!errors.title" />
            <p v-if="errors.title" class="field__error">{{ errors.title }}</p>
          </div>
          <div class="field">
            <label for="wiz-tagline">Tagline (optional)</label>
            <input id="wiz-tagline" v-model="site.tagline" type="text" maxlength="300" />
          </div>
          <div class="field">
            <label for="wiz-timezone">Time zone</label>
            <input id="wiz-timezone" v-model="site.timezone" type="text" aria-describedby="wiz-timezone-hint" :aria-invalid="!!errors.timezone" />
            <p id="wiz-timezone-hint" class="field__hint">For example Europe/London or Australia/Sydney.</p>
            <p v-if="errors.timezone" class="field__error">{{ errors.timezone }}</p>
          </div>
          <div class="field">
            <label for="wiz-locale">Language</label>
            <input id="wiz-locale" v-model="site.locale" type="text" aria-describedby="wiz-locale-hint" :aria-invalid="!!errors.locale" />
            <p id="wiz-locale-hint" class="field__hint">A language tag, such as en or en-AU.</p>
            <p v-if="errors.locale" class="field__error">{{ errors.locale }}</p>
          </div>
          <div class="wizard__nav"><button type="submit" class="btn btn--primary">Next</button></div>
        </form>

        <form v-else-if="step === 1" class="stack" novalidate @submit.prevent="next">
          <p class="muted">The first admin account. You’ll use it to log in.</p>
          <div class="field">
            <label for="wiz-email">Email</label>
            <input id="wiz-email" v-model="admin.email" type="email" autocomplete="username" required :aria-invalid="!!errors.email" />
            <p v-if="errors.email" class="field__error">{{ errors.email }}</p>
          </div>
          <div class="field">
            <label for="wiz-name">Name</label>
            <input id="wiz-name" v-model="admin.name" type="text" autocomplete="name" />
          </div>
          <div class="field">
            <label for="wiz-password">Password</label>
            <input id="wiz-password" v-model="admin.password" type="password" autocomplete="new-password" aria-describedby="wiz-password-hint" required :aria-invalid="!!errors.password" />
            <p id="wiz-password-hint" class="field__hint">At least 10 characters. A few unrelated words work well.</p>
            <p v-if="errors.password" class="field__error">{{ errors.password }}</p>
          </div>
          <div class="field">
            <label for="wiz-confirm">Password again</label>
            <input id="wiz-confirm" v-model="admin.confirm" type="password" autocomplete="new-password" required :aria-invalid="!!errors.confirm" />
            <p v-if="errors.confirm" class="field__error">{{ errors.confirm }}</p>
          </div>
          <div class="wizard__nav">
            <button type="button" class="btn" @click="go(0)">Back</button>
            <button type="submit" class="btn btn--primary">Next</button>
          </div>
        </form>

        <form v-else-if="step === 2" class="stack" @submit.prevent="next">
          <fieldset class="wizard__choices">
            <legend>Choose a theme</legend>
            <div v-for="t in info.themes ?? []" :key="t.id" class="wizard__choice">
              <input :id="`wiz-theme-${t.id}`" v-model="theme" type="radio" name="theme" :value="t.id" />
              <label :for="`wiz-theme-${t.id}`"><strong>{{ t.name }}</strong><span v-if="t.description" class="muted"> · {{ t.description }}</span></label>
            </div>
          </fieldset>
          <p class="field__hint">You can switch themes later in Appearance.</p>
          <div class="wizard__nav">
            <button type="button" class="btn" @click="go(1)">Back</button>
            <button type="submit" class="btn btn--primary">Next</button>
          </div>
        </form>

        <form v-else-if="step === 3" class="stack" @submit.prevent="next">
          <fieldset class="wizard__choices">
            <legend>AI provider (optional)</legend>
            <div v-for="(label, id) in PROVIDERS" :key="id" class="wizard__choice">
              <input :id="`wiz-ai-${id}`" v-model="provider" type="radio" name="provider" :value="id" />
              <label :for="`wiz-ai-${id}`">{{ label }}</label>
            </div>
          </fieldset>
          <p v-if="provider !== 'none'" class="alert alert--warning">
            The API key never goes in the browser or the database. Put it in the builder’s environment: set
            <code>CMS_LLM_PROVIDER={{ provider }}</code> and <code>CMS_LLM_API_KEY_FILE</code> in <code>deploy/.env</code>, then restart the builder.
          </p>
          <div class="wizard__nav">
            <button type="button" class="btn" @click="go(2)">Back</button>
            <button type="submit" class="btn btn--primary">Next</button>
          </div>
        </form>

        <form v-else-if="step === 4" class="stack" @submit.prevent="finish">
          <p>
            The <strong>master key</strong> protects the secrets this site stores (module API keys and passwords). It lives only in
            <code>data/secrets/master.key</code>. If the server is lost and you don’t have a copy, those secrets can’t be recovered.
          </p>
          <p>Save a copy somewhere safe <strong>away from this server</strong>, such as a password manager.</p>
          <div v-if="!key"><button type="button" class="btn" :disabled="busy" @click="showKey">{{ busy ? 'Loading…' : 'Show the master key' }}</button></div>
          <template v-else>
            <div class="field">
              <label for="wiz-key">Master key</label>
              <textarea id="wiz-key" :value="key.key" readonly rows="2" spellcheck="false" aria-describedby="wiz-key-hint" />
              <p id="wiz-key-hint" class="field__hint">Fingerprint <code>{{ key.fingerprint }}</code> (not secret: use it to check a copy).</p>
            </div>
            <p><a class="btn" :href="keyFile" download="wordrust-master-key.txt">Download the key file</a></p>
            <div class="field">
              <input id="wiz-saved" v-model="saved" type="checkbox" />
              <label for="wiz-saved">I’ve saved the master key somewhere safe, away from this server</label>
            </div>
          </template>
          <div class="wizard__nav">
            <button type="button" class="btn" @click="go(3)">Back</button>
            <button type="submit" class="btn btn--primary" :disabled="busy || !key || !saved">{{ busy ? 'Setting up…' : 'Finish setup' }}</button>
          </div>
        </form>

        <div v-else class="stack">
          <p class="alert alert--success" role="status">Your site is ready, and you’re logged in.</p>
          <p v-if="done?.warning" class="alert alert--warning">{{ done.warning }}</p>
          <p class="wizard__nav">
            <RouterLink class="btn btn--primary" to="/">Go to the dashboard</RouterLink>
            <a class="btn" href="/">View the site</a>
          </p>
        </div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.wizard {
  min-height: 100vh;
  display: grid;
  place-items: center;
  padding: 1rem;
}
.wizard__card {
  width: min(640px, 100%);
}
.wizard__brand {
  margin: 0;
  font-weight: 600;
}
.wizard__steps {
  display: flex;
  flex-wrap: wrap;
  gap: 0.25rem 1rem;
  padding: 0;
  margin: 0;
  list-style: none;
  counter-reset: step;
  font-size: 0.875rem;
}
.wizard__steps li {
  counter-increment: step;
}
.wizard__steps li::before {
  content: counter(step) '. ';
}
.wizard__steps li.current {
  font-weight: 700;
  text-decoration: underline;
  text-underline-offset: 0.3em;
}
.wizard__choices {
  border: 0;
  padding: 0;
  margin: 0;
}
.wizard__choices legend {
  font-weight: 600;
  margin-bottom: 0.5rem;
}
.wizard__choice {
  margin: 0.4rem 0;
}
.wizard__nav {
  display: flex;
  gap: 0.75rem;
  flex-wrap: wrap;
}
#wizard-step-heading {
  font-size: 1.1rem;
}
textarea[readonly] {
  font-family: ui-monospace, Menlo, Consolas, monospace;
  width: 100%;
}
</style>
