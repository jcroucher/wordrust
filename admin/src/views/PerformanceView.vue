<script setup lang="ts">
// E07-12: Developer → Performance. The perf harness's latest p95 per scenario
// (E15) and the checks gate's recent perf budgets (E11-11).
import { onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import { ApiError } from '../api'
import { siteApi, type PerfOverview } from '../siteApi'

const perf = ref<PerfOverview | null>(null)
const error = ref('')

function ms(v: number | null | undefined): string {
  return v === null || v === undefined ? '—' : `${v.toFixed(v < 10 ? 2 : 1)} ms`
}

onMounted(async () => {
  try {
    perf.value = await siteApi.perf()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Performance could not be loaded.'
  }
})
</script>

<template>
  <div class="page-head">
    <h1>Performance</h1>
  </div>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>
  <template v-if="perf">
    <h2>Benchmarks</h2>
    <p v-if="!perf.harness" class="muted">
      No benchmark report yet. Run <code>scripts/perf/run.sh</code> with <code>PERF_OUT</code> set to the data root's <code>perf/</code> ({{ perf.report_path }}).
    </p>
    <template v-else>
      <p class="muted">
        <span v-if="perf.harness.at">Measured {{ new Date(perf.harness.at).toLocaleString() }}.</span>
        <span v-if="perf.harness.targets_pass !== null"> Targets {{ perf.harness.targets_pass ? 'met' : 'missed' }}.</span>
        <span v-if="perf.harness.rss_mb_max"> Peak memory {{ Math.round(perf.harness.rss_mb_max) }} MB.</span>
      </p>
      <table class="table">
        <caption class="visually-hidden">Latest benchmark per scenario</caption>
        <thead>
          <tr>
            <th scope="col">Scenario</th>
            <th scope="col">p95</th>
            <th scope="col">p50</th>
            <th scope="col">p99</th>
            <th scope="col">Requests/s</th>
            <th scope="col">Target</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="s in perf.harness.scenarios" :key="s.key">
            <td>{{ s.label }}</td>
            <td><strong>{{ ms(s.p95_ms) }}</strong></td>
            <td>{{ ms(s.p50_ms) }}</td>
            <td>{{ ms(s.p99_ms) }}</td>
            <td>{{ s.rps === null ? '—' : Math.round(s.rps).toLocaleString() }}</td>
            <td><span :class="s.pass ? 'badge badge--published' : 'badge badge--danger'">{{ s.pass ? 'Met' : 'Missed' }}</span></td>
          </tr>
        </tbody>
      </table>
    </template>

    <h2>Change requests</h2>
    <p v-if="!perf.gate.length" class="muted">No change request has been timed yet.</p>
    <table v-else class="table">
      <caption class="visually-hidden">Perf budget of recent change requests</caption>
      <thead>
        <tr>
          <th scope="col">Change</th>
          <th scope="col">When</th>
          <th scope="col">Result</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="g in perf.gate" :key="`${g.change_request}/${g.sha}/${g.at}`">
          <td><RouterLink :to="`/changes/${g.change_request}`">{{ g.change_request }}</RouterLink> <code class="muted">{{ g.sha.slice(0, 8) }}</code></td>
          <td>{{ new Date(g.at).toLocaleString() }}</td>
          <td><span :class="g.status === 'failed' ? 'badge badge--danger' : 'badge badge--published'">{{ g.status }}</span> {{ g.summary }}</td>
        </tr>
      </tbody>
    </table>
  </template>
</template>
