<script setup lang="ts">
// E07-10: Developer → Jobs. The queue, dead letters, and retrying them.
import { onMounted, ref } from 'vue'
import { useRoute } from 'vue-router'
import { ApiError } from '../api'
import { siteApi, type JobEntry, type JobStatus } from '../siteApi'
import { announce } from '../store'

const route = useRoute()
const STATUSES: JobStatus[] = ['queued', 'running', 'done', 'dead']
const initial = String(route.query.status ?? '')
const status = ref<JobStatus | ''>(STATUSES.includes(initial as JobStatus) ? (initial as JobStatus) : '')
const items = ref<JobEntry[]>([])
const counts = ref<Partial<Record<JobStatus, number>>>({})
const error = ref('')
const retrying = ref('')

async function load() {
  error.value = ''
  try {
    const r = await siteApi.jobs({ status: status.value })
    items.value = r.items
    counts.value = r.counts
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Jobs could not be loaded.'
  }
}

async function retry(job: JobEntry) {
  retrying.value = job.id
  error.value = ''
  try {
    await siteApi.retryJob(job.id)
    announce(`${job.name} is queued again.`)
    await load()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'The job could not be retried.'
  } finally {
    retrying.value = ''
  }
}

function when(iso: string | null): string {
  return iso ? new Date(iso).toLocaleString() : '—'
}

onMounted(load)
</script>

<template>
  <div class="page-head">
    <h1>Jobs</h1>
  </div>
  <p class="muted">
    {{ counts.queued ?? 0 }} queued · {{ counts.running ?? 0 }} running · {{ counts.dead ?? 0 }} dead · {{ counts.done ?? 0 }} done
  </p>
  <div class="field field--inline">
    <label for="jobs-status">Status</label>
    <select id="jobs-status" v-model="status" @change="load">
      <option value="">All</option>
      <option value="dead">Dead (gave up)</option>
      <option value="queued">Queued</option>
      <option value="running">Running</option>
      <option value="done">Done</option>
    </select>
  </div>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>
  <p v-if="!items.length" class="muted">No jobs.</p>
  <table v-else class="list">
    <thead>
      <tr>
        <th scope="col">Job</th>
        <th scope="col">Module</th>
        <th scope="col">Status</th>
        <th scope="col">Attempts</th>
        <th scope="col">Last error</th>
        <th scope="col">Queued</th>
        <th scope="col"><span class="visually-hidden">Actions</span></th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="j in items" :key="j.id">
        <td><code>{{ j.name }}</code></td>
        <td>{{ j.module ?? 'core' }}</td>
        <td>{{ j.status }}</td>
        <td>{{ j.attempts }} / {{ j.max_attempts }}</td>
        <td class="job-error">{{ j.last_error ?? '' }}</td>
        <td>{{ when(j.created_at) }}</td>
        <td>
          <button v-if="j.status === 'dead'" type="button" class="btn" :disabled="retrying === j.id" :aria-label="`Retry ${j.name}`" @click="retry(j)">
            {{ retrying === j.id ? 'Retrying…' : 'Retry' }}
          </button>
        </td>
      </tr>
    </tbody>
  </table>
</template>

<style scoped>
.job-error {
  overflow-wrap: anywhere;
  max-width: 28rem;
}
</style>
