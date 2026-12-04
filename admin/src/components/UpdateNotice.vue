<script setup lang="ts">
// Core update notice (E07-11). Admins only; notify only — the upgrade itself
// runs on the server with `cms upgrade`.
import { onMounted, ref } from 'vue'
import { api, type UpdateStatus } from '../api'
import { store } from '../store'

const status = ref<UpdateStatus | null>(null)
const showNotes = ref(false)

onMounted(async () => {
  if (store.user?.role !== 'admin') return
  try {
    status.value = await api.updates()
  } catch {
    // The dashboard works without it.
  }
})
</script>

<template>
  <section v-if="status?.update_available && status.latest" class="card update-notice" aria-labelledby="update-notice-h">
    <h2 id="update-notice-h">wordrust {{ status.latest.version }} is available</h2>
    <p>You're running {{ status.current }}. {{ status.instructions }}</p>
    <p class="toolbar-row" style="margin: 0">
      <button type="button" class="btn" :aria-expanded="showNotes" aria-controls="update-notes" @click="showNotes = !showNotes">
        {{ showNotes ? 'Hide release notes' : 'Release notes' }}
      </button>
      <a v-if="status.latest.url" :href="status.latest.url" target="_blank" rel="noopener noreferrer">Release page<span class="visually-hidden"> (opens in a new tab)</span></a>
    </p>
    <div v-if="showNotes" id="update-notes">
      <article v-for="r in status.newer" :key="r.version" class="update-release">
        <h3>{{ r.name || r.version }}</h3>
        <p v-if="r.published_at" class="muted">{{ new Date(r.published_at).toLocaleDateString() }}</p>
        <!-- Notes are shown as plain text: the feed is external content. -->
        <pre class="update-notes-text">{{ r.notes || 'No notes.' }}</pre>
      </article>
    </div>
  </section>
  <p v-else-if="status?.error" class="muted update-error">Couldn't check for updates: {{ status.error }}</p>
</template>

<style scoped>
.update-notice h2 {
  margin-top: 0;
  font-size: 1.1rem;
}
.update-release h3 {
  font-size: 1rem;
  margin: 1rem 0 0.25rem;
}
.update-notes-text {
  white-space: pre-wrap;
  font: inherit;
  margin: 0;
}
</style>
