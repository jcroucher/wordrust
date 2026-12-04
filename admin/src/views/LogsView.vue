<script setup lang="ts">
// E07-10: Developer → Logs. This process's recent events, redacted on the
// server, with the module each one is about.
import { onMounted, reactive, ref } from 'vue'
import { ApiError } from '../api'
import { siteApi, type LogEntry } from '../siteApi'

const filter = reactive({ module: '', level: '', q: '' })
const items = ref<LogEntry[]>([])
const modules = ref<string[]>([])
const error = ref('')

async function load() {
  error.value = ''
  try {
    const r = await siteApi.logs({ ...filter })
    items.value = r.items
    modules.value = r.modules
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Logs could not be loaded.'
  }
}

onMounted(load)
</script>

<template>
  <div class="page-head">
    <h1>Logs</h1>
  </div>
  <p class="muted">The latest events of this server process. Secrets are removed before they are kept.</p>
  <form class="filters" @submit.prevent="load">
    <div class="field">
      <label for="log-module">Module</label>
      <select id="log-module" v-model="filter.module">
        <option value="">All</option>
        <option value="core">Core only</option>
        <option v-for="m in modules" :key="m" :value="m">{{ m }}</option>
      </select>
    </div>
    <div class="field">
      <label for="log-level">Level</label>
      <select id="log-level" v-model="filter.level">
        <option value="">Info and up</option>
        <option value="warn">Warnings and errors</option>
        <option value="error">Errors</option>
      </select>
    </div>
    <div class="field">
      <label for="log-q">Contains</label>
      <input id="log-q" v-model="filter.q" type="search" />
    </div>
    <div><button type="submit" class="btn">Filter</button></div>
  </form>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>
  <p v-else-if="!items.length" class="muted">Nothing logged that matches.</p>
  <table v-else class="list">
    <thead>
      <tr>
        <th scope="col">Time</th>
        <th scope="col">Level</th>
        <th scope="col">Module</th>
        <th scope="col">Message</th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="e in items" :key="e.seq">
        <td>{{ new Date(e.at).toLocaleTimeString() }}</td>
        <td><span :class="['badge', e.level === 'ERROR' || e.level === 'WARN' ? 'badge--warning' : '']">{{ e.level }}</span></td>
        <td>{{ e.module ?? 'core' }}</td>
        <td>
          <span class="log-message">{{ e.message }}</span>
          <span v-if="e.fields" class="muted log-fields">{{ e.fields }}</span>
          <span class="muted log-fields">{{ e.target }}</span>
        </td>
      </tr>
    </tbody>
  </table>
</template>

<style scoped>
.filters {
  display: flex;
  flex-wrap: wrap;
  gap: 0.75rem 1rem;
  align-items: flex-end;
  margin-bottom: 1rem;
}
.filters .field {
  margin: 0;
}
.log-message,
.log-fields {
  display: block;
  overflow-wrap: anywhere;
}
.log-fields {
  font-family: ui-monospace, Menlo, Consolas, monospace;
  font-size: 0.8rem;
}
</style>
