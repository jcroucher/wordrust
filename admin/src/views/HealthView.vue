<script setup lang="ts">
// E07-10: Developer → Health. Database, jobs backlog, release and disk.
import { onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import { ApiError } from '../api'
import { siteApi, type HealthReport } from '../siteApi'

const report = ref<HealthReport | null>(null)
const error = ref('')
const loading = ref(false)

function bytes(n: number | null): string {
  if (n === null) return 'unknown'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let v = n
  let i = 0
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024
    i++
  }
  return `${v.toFixed(i ? 1 : 0)} ${units[i]}`
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    report.value = await siteApi.health()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Health could not be loaded.'
  } finally {
    loading.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="page-head">
    <h1>Health</h1>
    <button type="button" class="btn" :disabled="loading" @click="load">{{ loading ? 'Checking…' : 'Check again' }}</button>
  </div>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>
  <template v-if="report">
    <p v-if="report.ok" class="alert alert--success" role="status">Everything looks healthy.</p>
    <div v-else class="alert alert--warning" role="status">
      <p>Needs attention:</p>
      <ul>
        <li v-for="w in report.warnings" :key="w">{{ w }}</li>
      </ul>
    </div>
    <dl class="health">
      <div class="card">
        <dt>Database</dt>
        <dd>{{ report.database.ok ? 'Answering' : 'Not answering' }} · {{ report.database.round_trip_ms }} ms round trip · {{ report.database.connections }} connections ({{ report.database.idle }} idle)</dd>
      </div>
      <div class="card">
        <dt>Jobs</dt>
        <dd>
          {{ report.jobs.ready }} ready, {{ report.jobs.running }} running, {{ report.jobs.scheduled }} scheduled ·
          <RouterLink to="/developer/jobs?status=dead">{{ report.jobs.dead }} dead</RouterLink> ·
          {{ report.jobs.done_last_day }} done in the last day
          <template v-if="report.jobs.oldest_ready_seconds !== null"> · oldest waiting {{ report.jobs.oldest_ready_seconds }} s</template>
        </dd>
      </div>
      <div class="card">
        <dt>Release</dt>
        <dd>
          <template v-if="report.release.active"><code>{{ report.release.active.commit.slice(0, 12) }}</code> active</template>
          <template v-else>No release yet (the boot configuration)</template>
          · theme {{ report.release.theme ?? 'none' }} · {{ report.release.modules }} module(s) · core {{ report.version }}
        </dd>
      </div>
      <div class="card">
        <dt>Disk</dt>
        <dd>{{ bytes(report.disk.free_bytes) }} free of {{ bytes(report.disk.total_bytes) }} under <code>{{ report.disk.data_root }}</code></dd>
      </div>
    </dl>
  </template>
</template>

<style scoped>
.health {
  display: grid;
  gap: 1rem;
  margin: 1rem 0 0;
}
.health dt {
  font-weight: 600;
}
.health dd {
  margin: 0.25rem 0 0;
}
</style>
