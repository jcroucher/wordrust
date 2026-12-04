<script setup lang="ts">
// E07-12: Developer → Contracts. Every contract in the live release's
// registry, who provides it and who subscribes, and its version.
import { computed, onMounted, ref } from 'vue'
import { ApiError } from '../api'
import { siteApi, type Registry } from '../siteApi'

const registry = ref<Registry | null>(null)
const error = ref('')
const kind = ref('')

const KINDS: Record<string, string> = {
  command: 'Command',
  query: 'Query',
  event: 'Event',
  interceptor: 'Interceptor',
  filter: 'Filter',
}

const rows = computed(() =>
  Object.entries(registry.value?.contracts ?? {})
    .filter(([, c]) => !kind.value || c.kind === kind.value)
    .map(([name, c]) => ({ name, ...c })),
)

function version(name: string, minor?: number): string {
  const major = name.split('@')[1]
  if (!major) return '—'
  return minor ? `@${major}.${minor}` : `@${major}`
}

onMounted(async () => {
  try {
    registry.value = await siteApi.registry()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'The registry could not be loaded.'
  }
})
</script>

<template>
  <div class="page-head">
    <h1>Contracts</h1>
  </div>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>
  <template v-if="registry">
    <div class="toolbar-row">
      <div class="field">
        <label for="contracts-kind">Kind</label>
        <select id="contracts-kind" v-model="kind">
          <option value="">All</option>
          <option v-for="(label, k) in KINDS" :key="k" :value="k">{{ label }}</option>
        </select>
      </div>
    </div>
    <p v-if="!rows.length" class="muted">No contracts in the live release.</p>
    <table v-else class="table">
      <caption class="visually-hidden">Contracts of the live release</caption>
      <thead>
        <tr>
          <th scope="col">Contract</th>
          <th scope="col">Kind</th>
          <th scope="col">Provided by</th>
          <th scope="col">Subscribers</th>
          <th scope="col">Version</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="c in rows" :key="c.name">
          <td><code>{{ c.name }}</code><span v-if="c.permission" class="muted"> · {{ c.permission }}</span></td>
          <td>{{ KINDS[c.kind] ?? c.kind }}</td>
          <td>{{ c.owner }}</td>
          <td>
            <span v-if="!c.subscribers?.length" class="muted">—</span>
            <span v-for="(s, i) in c.subscribers ?? []" :key="s.module">{{ i ? ', ' : '' }}{{ s.module }}<span v-if="s.fail_closed" class="badge badge--warning"> fails closed</span></span>
          </td>
          <td>
            {{ version(c.name, c.minor) }}
            <span v-if="c.deprecated" class="badge badge--warning">Deprecated<span v-if="c.deprecated.replacement">: use {{ c.deprecated.replacement }}</span></span>
          </td>
        </tr>
      </tbody>
    </table>
    <template v-if="registry.egress_allow_list?.length">
      <h2>Outbound hosts</h2>
      <ul>
        <li v-for="h in registry.egress_allow_list" :key="h"><code>{{ h }}</code></li>
      </ul>
    </template>
  </template>
</template>
