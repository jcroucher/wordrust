<script setup lang="ts">
// AI changes (E12-04): ask the agent for a change in plain words, follow its
// change requests, and open one's card.
import { computed, onMounted, ref } from 'vue'
import { RouterLink, useRouter } from 'vue-router'
import { api, ApiError, type AgentStatus, type ChangeRequest } from '../api'
import ChangeRequestCard from '../components/ChangeRequestCard.vue'
import { OFFLINE_REASON, STATUS_LABEL } from '../changes'
import { announce, store } from '../store'

const props = defineProps<{ id?: string }>()
const router = useRouter()

const items = ref<ChangeRequest[]>([])
const loading = ref(true)
const error = ref('')
const message = ref('')
const sending = ref(false)
const sendError = ref('')
// Unknown until it loads, and when it can't: then nothing is disabled.
const agent = ref<AgentStatus | null>(null)
const offline = computed(() => agent.value !== null && !agent.value.online)

const isAdmin = computed(() => store.user?.role === 'admin')

async function load() {
  loading.value = true
  error.value = ''
  api.agentStatus().then(
    (s) => (agent.value = s),
    () => (agent.value = null),
  )
  try {
    items.value = await api.changeRequests()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Changes could not be loaded.'
  } finally {
    loading.value = false
  }
}

async function ask() {
  const text = message.value.trim()
  if (!text) return
  sending.value = true
  sendError.value = ''
  try {
    const cr = await api.askForChange(text)
    message.value = ''
    announce('Sent. The agent is reading your request.')
    await load()
    await router.push({ name: 'change', params: { id: cr.id } })
  } catch (e) {
    sendError.value = e instanceof Error ? e.message : 'The request could not be sent.'
  } finally {
    sending.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="page-head">
    <h1>AI changes</h1>
    <button type="button" class="btn" :disabled="loading" @click="load">Refresh</button>
  </div>

  <div v-if="offline" class="alert alert--warning" role="status">
    <strong>The AI agent is offline.</strong>
    {{ OFFLINE_REASON[agent!.reason ?? ''] ?? '' }}
    <span v-if="agent!.error" class="muted">({{ agent!.error }})</span>
    Everything else works as usual: content, media, the store, the visual editor and releases don’t need it.
  </div>

  <form v-if="isAdmin" class="card stack" @submit.prevent="ask">
    <div class="field">
      <label for="ask-change">Ask for a change</label>
      <textarea
        id="ask-change"
        v-model="message"
        rows="3"
        maxlength="8000"
        aria-describedby="ask-change-hint"
        :disabled="offline"
        required
      />
      <p id="ask-change-hint" class="field__hint">
        Describe what the site should do. The agent plans it for your approval first; nothing goes live until you approve it.
      </p>
    </div>
    <p v-if="sendError" class="field__error" role="alert">{{ sendError }}</p>
    <div class="toolbar-row">
      <button type="submit" class="btn btn--primary" :disabled="sending || offline">{{ sending ? 'Sending…' : 'Send' }}</button>
    </div>
  </form>

  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>
  <p v-else-if="loading" class="muted">Loading changes…</p>
  <p v-else-if="!items.length" class="muted">No changes yet.</p>

  <div class="changes">
    <ul v-if="items.length" class="changes__list" aria-label="Change requests, newest first">
      <li v-for="c in items" :key="c.id">
        <RouterLink
          :to="{ name: 'change', params: { id: c.id } }"
          :aria-current="c.id === props.id ? 'page' : undefined"
          class="changes__link"
        >
          <span class="changes__title">{{ c.title }}</span>
          <span class="muted">{{ STATUS_LABEL[c.status] ?? c.status }}</span>
        </RouterLink>
      </li>
    </ul>
    <ChangeRequestCard v-if="props.id" :id="props.id" @changed="load" />
  </div>
</template>

<style scoped>
.changes {
  display: grid;
  grid-template-columns: minmax(12rem, 18rem) 1fr;
  gap: 1rem;
  margin-top: 1rem;
  align-items: start;
}
@media (max-width: 800px) {
  .changes {
    grid-template-columns: 1fr;
  }
}
.changes__list {
  list-style: none;
  padding: 0;
  margin: 0;
  display: grid;
  gap: 0.25rem;
}
.changes__link {
  display: grid;
  padding: 0.5rem;
  border-radius: 4px;
  text-decoration: none;
}
.changes__link[aria-current='page'] {
  outline: 2px solid var(--success);
}
.changes__title {
  font-weight: 600;
}
</style>
