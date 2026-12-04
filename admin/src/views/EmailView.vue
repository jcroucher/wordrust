<script setup lang="ts">
// E09b-01 / E09b-04: the transport (capture or SMTP), a test send, and the
// delivery log with masked recipients. Admins only.
import { onMounted, ref } from 'vue'
import { api, ApiError, type EmailLogEntry, type EmailSettings, type EmailStatus } from '../api'
import { announce } from '../store'
import { useStepUp } from '../stepUp'

const settings = ref<EmailSettings | null>(null)
const log = ref<EmailLogEntry[]>([])
const filter = ref<EmailStatus | ''>('')
const error = ref('')
const stepUp = useStepUp()

const transport = ref<'capture' | 'smtp'>('capture')
const saving = ref(false)
const settingsError = ref('')

const testTo = ref('')
const testing = ref(false)
const testResult = ref('')
const testError = ref('')

function when(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : '—'
}

async function loadLog() {
  try {
    log.value = await api.emailLog(filter.value)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'The delivery log could not be loaded.'
  }
}

async function load() {
  error.value = ''
  try {
    settings.value = await api.emailSettings()
    transport.value = settings.value.selected === 'smtp' ? 'smtp' : 'capture'
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Email settings could not be loaded.'
  }
  await loadLog()
}

async function saveTransport() {
  saving.value = true
  settingsError.value = ''
  try {
    if (transport.value === 'smtp') await stepUp.ensure()
    settings.value = await api.setEmailTransport(transport.value)
    announce(transport.value === 'smtp' ? 'Email now goes out through SMTP.' : 'Email is now captured, not sent.')
  } catch (e) {
    settingsError.value = stepUp.message(e, 'The transport could not be changed.')
  } finally {
    saving.value = false
  }
}

async function sendTest() {
  testing.value = true
  testResult.value = ''
  testError.value = ''
  try {
    const r = await api.testEmail(testTo.value.trim() || undefined)
    testResult.value = r.status === 'captured' ? 'Captured (not sent): it’s in the log below.' : 'Sent. Check the inbox.'
    announce(testResult.value)
  } catch (e) {
    testError.value = e instanceof ApiError ? e.message : 'The test email could not be sent.'
  } finally {
    testing.value = false
    await loadLog()
  }
}

onMounted(load)
</script>

<template>
  <div class="page-head">
    <h1>Email</h1>
  </div>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>

  <section v-if="settings" class="card stack" aria-labelledby="transport-heading">
    <h2 id="transport-heading">Delivery</h2>
    <p v-if="settings.capture_only" class="alert alert--warning">
      This server only captures email (a preview, sandbox or capture-only host). Nothing reaches real recipients.
    </p>
    <form @submit.prevent="saveTransport">
      <fieldset class="field">
        <legend>Transport</legend>
        <div>
          <input id="transport-capture" v-model="transport" type="radio" value="capture" />
          <label for="transport-capture">Capture: record email here without sending it</label>
        </div>
        <div>
          <input id="transport-smtp" v-model="transport" type="radio" value="smtp" :disabled="!settings.smtp.host" />
          <label for="transport-smtp">
            SMTP<template v-if="settings.smtp.host">: {{ settings.smtp.host }}:{{ settings.smtp.port ?? 'default' }} ({{ settings.smtp.tls }})</template>
            <template v-else> (no server configured; set <code>CMS_SMTP_HOST</code>)</template>
          </label>
        </div>
      </fieldset>
      <p v-if="settings.smtp.host" class="field__hint">
        Account: {{ settings.smtp.username ?? 'none' }}, password {{ settings.smtp.password_set ? 'set' : 'not set' }}.
      </p>
      <div v-if="transport === 'smtp' && stepUp.needsPassword.value" class="field">
        <label for="email-password">Your password</label>
        <input id="email-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" aria-describedby="email-password-hint" />
        <p id="email-password-hint" class="field__hint">Sending to real recipients needs your password again.</p>
      </div>
      <p v-if="settingsError" class="field__error" role="alert">{{ settingsError }}</p>
      <button type="submit" class="btn btn--primary" :disabled="saving">{{ saving ? 'Saving…' : 'Save' }}</button>
    </form>
  </section>

  <section class="card stack" aria-labelledby="test-heading">
    <h2 id="test-heading">Send a test email</h2>
    <form @submit.prevent="sendTest">
      <div class="field">
        <label for="test-to">To</label>
        <input id="test-to" v-model="testTo" type="email" placeholder="you (leave empty)" aria-describedby="test-to-hint" />
        <p id="test-to-hint" class="field__hint">Leave it empty to send it to yourself.</p>
      </div>
      <p v-if="testResult" class="alert alert--success" role="status">{{ testResult }}</p>
      <p v-if="testError" class="alert alert--error" role="alert">{{ testError }}</p>
      <button type="submit" class="btn" :disabled="testing">{{ testing ? 'Sending…' : 'Send test email' }}</button>
    </form>
  </section>

  <h2>Delivery log</h2>
  <div class="field field--inline">
    <label for="log-filter">Status</label>
    <select id="log-filter" v-model="filter" @change="loadLog">
      <option value="">All</option>
      <option value="queued">Queued</option>
      <option value="failed">Retrying</option>
      <option value="dead">Dead (gave up)</option>
      <option value="sent">Sent</option>
      <option value="captured">Captured</option>
    </select>
  </div>
  <p v-if="!log.length" class="muted">No email yet.</p>
  <table v-else class="list">
    <thead>
      <tr>
        <th scope="col">Queued</th>
        <th scope="col">To</th>
        <th scope="col">Template</th>
        <th scope="col">Status</th>
        <th scope="col">Attempts</th>
        <th scope="col">Error</th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="e in log" :key="e.id">
        <td>{{ when(e.created_at) }}</td>
        <td>{{ e.to }}</td>
        <td><code>{{ e.template }}</code></td>
        <td>{{ e.status }}</td>
        <td>{{ e.attempts }}</td>
        <td>{{ e.error ?? '' }}</td>
      </tr>
    </tbody>
  </table>
</template>

<style scoped>
fieldset {
  border: 0;
  padding: 0;
}
</style>
