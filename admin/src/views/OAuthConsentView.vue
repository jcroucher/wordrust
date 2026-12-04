<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api, ApiError, SCOPES, type OAuthConsent } from '../api'
import { store } from '../store'

// The /oauth/authorize query, byte for byte: the server validates it again on
// every call, and `resource` may repeat, so it isn't rebuilt from route.query.
const query = window.location.search.replace(/^\?/, '')

const consent = ref<OAuthConsent | null>(null)
const chosen = ref<string[]>([])
const loading = ref(true)
const busy = ref(false)
const error = ref('')

const redirectHost = computed(() => {
  try {
    return consent.value ? new URL(consent.value.redirect_uri).host : ''
  } catch {
    return consent.value?.redirect_uri ?? ''
  }
})

function label(scope: string): string {
  return SCOPES.find((s) => s.id === scope)?.label ?? scope
}

function message(e: unknown, fallback: string): string {
  if (e instanceof ApiError && e.status === 403) return 'Only staff accounts can connect apps to this site.'
  if (e instanceof ApiError && e.code === 'oauth_request_refused') return `This app’s request can’t be completed: ${e.message}`
  return e instanceof Error ? e.message : fallback
}

// Leaving the admin for the client's redirect URI (a prop so tests can see it).
const props = withDefaults(defineProps<{ navigate?: (location: string) => void }>(), {
  navigate: (location: string) => window.location.assign(location),
})

function go(location: string) {
  props.navigate(location)
}

onMounted(async () => {
  try {
    const step = await api.oauthConsent(query)
    if ('redirect' in step) return go(step.redirect)
    consent.value = step.consent
    chosen.value = [...step.consent.scopes]
  } catch (e) {
    error.value = message(e, 'The request could not be loaded.')
  } finally {
    loading.value = false
  }
})

async function allow() {
  busy.value = true
  error.value = ''
  try {
    go((await api.oauthApprove(query, chosen.value)).redirect)
  } catch (e) {
    error.value = message(e, 'Access could not be granted.')
    busy.value = false
  }
}

async function deny() {
  busy.value = true
  error.value = ''
  try {
    go((await api.oauthDeny(query)).redirect)
  } catch (e) {
    error.value = message(e, 'The request could not be declined.')
    busy.value = false
  }
}
</script>

<template>
  <div class="consent">
    <div class="card consent__card stack">
      <h1>Allow access?</h1>
      <p v-if="loading" class="muted">Checking the request…</p>
      <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
      <form v-if="consent" class="stack" @submit.prevent="allow">
        <p>
          <strong>{{ consent.client_name ?? consent.client_id }}</strong>
          wants to work on this site as <strong>{{ store.user?.email }}</strong>.
        </p>
        <dl class="consent__facts">
          <dt>App ID</dt>
          <dd><code>{{ consent.client_id }}</code><template v-if="consent.client_name"> (the name above is the app’s own)</template></dd>
          <dt>Sends you back to</dt>
          <dd><code>{{ redirectHost }}</code></dd>
        </dl>
        <fieldset class="field">
          <legend>It may</legend>
          <div v-for="s in consent.scopes" :key="s">
            <input :id="`consent-${s}`" v-model="chosen" type="checkbox" :value="s" />
            <label :for="`consent-${s}`">{{ label(s) }} <code>{{ s }}</code></label>
          </div>
          <p class="field__hint">Untick anything you don’t want to allow. It can never do more than your role allows.</p>
        </fieldset>
        <p v-if="!chosen.length" class="field__hint">Choose at least one, or deny.</p>
        <div class="toolbar-row">
          <button type="submit" class="btn btn--primary" :disabled="busy || !chosen.length">Allow</button>
          <button type="button" class="btn" :disabled="busy" @click="deny">Deny</button>
        </div>
      </form>
    </div>
  </div>
</template>

<style scoped>
.consent {
  min-height: 100vh;
  display: grid;
  place-items: center;
  padding: 1rem;
}
.consent__card {
  width: min(480px, 100%);
}
.consent__facts {
  display: grid;
  grid-template-columns: auto 1fr;
  gap: 0.25rem 1rem;
  margin: 0;
}
.consent__facts dd {
  margin: 0;
  overflow-wrap: anywhere;
}
fieldset {
  border: 0;
  padding: 0;
}
</style>
