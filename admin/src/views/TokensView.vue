<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { api, ApiError, SCOPES, type AccessToken, type McpCall, type OAuthGrant, type Role, type TokenScope } from '../api'
import { announce, store } from '../store'

const ROLE_RANK: Record<Role, number> = { subscriber: 0, author: 1, editor: 2, admin: 3 }

const items = ref<AccessToken[]>([])
const apps = ref<OAuthGrant[]>([])
const calls = ref<McpCall[]>([])
const loading = ref(true)
const error = ref('')

const name = ref('')
const role = ref<Role>('author')
const scopes = ref<TokenScope[]>(['content:read', 'content:write'])
const days = ref(90)
const password = ref('')
const steppedUpUntil = ref(0)
const busy = ref(false)
const formError = ref('')
const created = ref<string | null>(null)
const createdHeading = ref<HTMLElement | null>(null)

const mcpUrl = `${window.location.origin}/mcp`
const isAdmin = computed(() => store.user?.role === 'admin')
const needsPassword = computed(() => steppedUpUntil.value <= Date.now())
const roles = computed<Role[]>(() => {
  const mine = ROLE_RANK[store.user?.role ?? 'author']
  return (['author', 'editor', 'admin'] as Role[]).filter((r) => ROLE_RANK[r] <= mine)
})
// A scope the token's role can't use is never offered (E13-12).
const offered = computed(() => SCOPES.filter((s) => role.value === 'admin' || !s.adminOnly))
watch(offered, (now) => {
  scopes.value = scopes.value.filter((id) => now.some((s) => s.id === id))
})

function when(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : '—'
}

function status(t: AccessToken): string {
  if (t.revoked_at) return 'Revoked'
  if (Date.parse(t.expires_at) <= Date.now()) return 'Expired'
  return 'Active'
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    ;[items.value, apps.value] = await Promise.all([api.tokens(), api.oauthGrants()])
    if (isAdmin.value) calls.value = await api.mcpCalls(50)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Tokens could not be loaded.'
  } finally {
    loading.value = false
  }
}

async function create() {
  busy.value = true
  formError.value = ''
  try {
    if (needsPassword.value) {
      const s = await api.stepUp(password.value)
      steppedUpUntil.value = Date.parse(s.stepped_up_until)
      password.value = ''
    }
    const t = await api.createToken({ name: name.value.trim(), role: role.value, scopes: scopes.value, expires_in_days: days.value })
    created.value = t.token
    name.value = ''
    announce('Token created. Copy it now; it won’t be shown again.')
    await load()
    await nextTick()
    createdHeading.value?.focus()
  } catch (e) {
    if (e instanceof ApiError && e.code === 'step_up_required') {
      steppedUpUntil.value = 0
      formError.value = 'Confirm your password to create a token.'
    } else if (e instanceof ApiError && e.code === 'invalid_credentials') {
      formError.value = 'That password isn’t right.'
    } else if (e instanceof ApiError && e.fields) {
      formError.value = Object.values(e.fields).join(' ')
    } else {
      formError.value = e instanceof Error ? e.message : 'The token could not be created.'
    }
  } finally {
    busy.value = false
  }
}

async function revoke(t: AccessToken) {
  try {
    await api.revokeToken(t.id)
    announce(`Revoked ${t.name}.`)
    await load()
  } catch (e) {
    error.value = e instanceof Error ? e.message : 'The token could not be revoked.'
  }
}

async function disconnect(g: OAuthGrant) {
  try {
    await api.oauthRevokeGrant(g.client_id)
    announce(`Disconnected ${g.client_name ?? g.client_id}.`)
    await load()
  } catch (e) {
    error.value = e instanceof Error ? e.message : 'The app could not be disconnected.'
  }
}

onMounted(() => {
  role.value = store.user?.role ?? 'author'
  load()
})
</script>

<template>
  <div class="page-head">
    <h1>Access tokens</h1>
  </div>
  <p>
    Personal access tokens let MCP clients such as Claude Code work on the site as you, limited to the role and scopes you
    choose. Tokens can never deploy, approve changes or read user accounts.
  </p>

  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>

  <section v-if="created" class="card stack" aria-labelledby="created-heading">
    <h2 id="created-heading" ref="createdHeading" tabindex="-1">Copy your new token</h2>
    <p>It won’t be shown again. Use it as a bearer token, for example:</p>
    <label for="created-token">Token</label>
    <input id="created-token" class="mono" type="text" readonly :value="created" @focus="($event.target as HTMLInputElement).select()" />
    <pre class="mono">claude mcp add --transport http wordrust {{ mcpUrl }} --header "Authorization: Bearer {{ created }}"</pre>
    <div class="toolbar-row">
      <button type="button" class="btn" @click="created = null">Done</button>
    </div>
  </section>

  <section class="card stack" aria-labelledby="new-heading">
    <h2 id="new-heading">New token</h2>
    <form @submit.prevent="create">
      <div class="field">
        <label for="token-name">Name</label>
        <input id="token-name" v-model="name" type="text" maxlength="100" required aria-describedby="token-name-hint" />
        <p id="token-name-hint" class="field__hint">Where it’s used, e.g. “Claude Code on my laptop”.</p>
      </div>
      <div class="field">
        <label for="token-role">Acts as</label>
        <select id="token-role" v-model="role">
          <option v-for="r in roles" :key="r" :value="r">{{ r }}</option>
        </select>
      </div>
      <fieldset class="field">
        <legend>Scopes</legend>
        <div v-for="s in offered" :key="s.id">
          <input :id="`scope-${s.id}`" v-model="scopes" type="checkbox" :value="s.id" />
          <label :for="`scope-${s.id}`">{{ s.label }} <code>{{ s.id }}</code></label>
        </div>
      </fieldset>
      <div class="field">
        <label for="token-days">Expires after (days)</label>
        <input id="token-days" v-model.number="days" type="number" min="1" max="365" required />
      </div>
      <div v-if="needsPassword" class="field">
        <label for="token-password">Your password</label>
        <input id="token-password" v-model="password" type="password" autocomplete="current-password" required aria-describedby="token-password-hint" />
        <p id="token-password-hint" class="field__hint">Creating a token needs your password again (valid for five minutes).</p>
      </div>
      <p v-if="formError" class="field__error" role="alert">{{ formError }}</p>
      <button type="submit" class="btn btn--primary" :disabled="busy || !scopes.length">{{ busy ? 'Creating…' : 'Create token' }}</button>
    </form>
  </section>

  <h2>Your tokens</h2>
  <p v-if="loading" class="muted">Loading tokens…</p>
  <p v-else-if="!items.length" class="muted">No tokens yet.</p>
  <table v-else class="list">
    <thead>
      <tr>
        <th scope="col">Name</th>
        <th scope="col">Status</th>
        <th scope="col">Role and scopes</th>
        <th scope="col">Last used</th>
        <th scope="col">Expires</th>
        <th scope="col"><span class="visually-hidden">Actions</span></th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="t in items" :key="t.id">
        <td>{{ t.name }} <code>…{{ t.hint }}</code></td>
        <td>{{ status(t) }}</td>
        <td>{{ t.role }}: {{ t.scopes.join(', ') }}</td>
        <td>{{ when(t.last_used_at) }}</td>
        <td>{{ when(t.expires_at) }}</td>
        <td>
          <button v-if="status(t) === 'Active'" type="button" class="btn btn--danger" :aria-label="`Revoke ${t.name}`" @click="revoke(t)">
            Revoke
          </button>
        </td>
      </tr>
    </tbody>
  </table>

  <h2>Connected apps</h2>
  <p class="muted">Apps you allowed to use the site as you, over OAuth. Disconnecting one stops it at its next request; using it again asks you again.</p>
  <p v-if="!loading && !apps.length" class="muted">No connected apps.</p>
  <table v-else-if="apps.length" class="list">
    <thead>
      <tr>
        <th scope="col">App</th>
        <th scope="col">Scopes</th>
        <th scope="col">Connected</th>
        <th scope="col"><span class="visually-hidden">Actions</span></th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="g in apps" :key="g.client_id">
        <td>
          {{ g.client_name ?? g.client_id }}
          <br v-if="g.client_name" /><code v-if="g.client_name">{{ g.client_id }}</code>
        </td>
        <td>{{ g.scopes.join(', ') }}</td>
        <td>{{ when(g.since) }}</td>
        <td>
          <button type="button" class="btn btn--danger" :aria-label="`Disconnect ${g.client_name ?? g.client_id}`" @click="disconnect(g)">
            Disconnect
          </button>
        </td>
      </tr>
    </tbody>
  </table>

  <template v-if="isAdmin">
    <h2>Recent MCP activity</h2>
    <p v-if="!calls.length" class="muted">No MCP calls yet.</p>
    <table v-else class="list">
      <thead>
        <tr>
          <th scope="col">When</th>
          <th scope="col">User</th>
          <th scope="col">Tool</th>
          <th scope="col">Outcome</th>
          <th scope="col">Duration</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="c in calls" :key="c.id">
          <td>{{ when(c.at) }}</td>
          <td>{{ c.user_email ?? '—' }}</td>
          <td><code>{{ c.tool }}</code></td>
          <td>{{ c.details.outcome }}</td>
          <td>{{ c.details.duration_ms ?? '—' }} ms</td>
        </tr>
      </tbody>
    </table>
  </template>
</template>

<style scoped>
.mono {
  font-family: ui-monospace, monospace;
  width: 100%;
  overflow-x: auto;
  white-space: pre-wrap;
  word-break: break-all;
}
fieldset {
  border: 0;
  padding: 0;
}
</style>
