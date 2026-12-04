<script setup lang="ts">
// An item's revision history with preview and restore (E03-11, E04-06).
import { ref, watch } from 'vue'
import { api, ApiError, type ObjectRecord, type RevisionSummary } from '../api'
import { announce } from '../store'

const props = defineProps<{ type: string; id: string; version: number; dirty: boolean }>()
const emit = defineEmits<{ restored: [record: ObjectRecord]; conflict: [] }>()

const items = ref<RevisionSummary[]>([])
const error = ref('')
const busy = ref(false)

async function load() {
  try {
    items.value = await api.revisions(props.type, props.id)
    error.value = ''
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the history.'
  }
}
// Every save makes a revision, so reload when the version moves.
watch(() => [props.id, props.version], load, { immediate: true })

async function restore(r: RevisionSummary) {
  const lose = props.dirty ? ' Your unsaved changes will be lost.' : ''
  if (!window.confirm(`Restore revision ${r.rev}? Its content is saved as a new version.${lose}`)) return
  busy.value = true
  try {
    const rec = await api.restoreRevision(props.type, props.id, r.rev, props.version)
    announce(`Restored revision ${r.rev}.`)
    emit('restored', rec)
  } catch (e) {
    if (e instanceof ApiError && e.isConflict) emit('conflict')
    else error.value = e instanceof ApiError ? e.message : 'Could not restore it.'
  } finally {
    busy.value = false
  }
}

async function preview(r: RevisionSummary) {
  try {
    const link = await api.previewObject(props.type, props.id, r.rev)
    window.open(link.url, '_blank', 'noopener')
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not open the preview.'
  }
}

function when(iso: string): string {
  const d = new Date(iso)
  return isNaN(d.getTime()) ? iso : d.toLocaleString()
}
</script>

<template>
  <section class="card" aria-labelledby="revisions-title">
    <h2 id="revisions-title" style="margin-top: 0; font-size: 1rem">History</h2>
    <p v-if="error" class="field__error" role="alert">{{ error }}</p>
    <p v-if="!items.length && !error" class="muted">No revisions yet.</p>
    <ol class="revisions">
      <li v-for="(r, i) in items" :key="r.rev">
        <div>
          <strong>Revision {{ r.rev }}</strong>
          <span v-if="i === 0" class="muted"> (current)</span>
          <span v-if="r.restored_from" class="muted"> · restored from {{ r.restored_from }}</span>
        </div>
        <div class="muted">
          <time :datetime="r.created_at">{{ when(r.created_at) }}</time>
          <template v-if="r.author_name"> · {{ r.author_name }}</template>
          <template v-if="r.status"> · {{ r.status }}</template>
        </div>
        <div v-if="r.title" class="revisions__title">{{ r.title }}</div>
        <div class="toolbar-row" style="margin: 0.25rem 0 0">
          <button type="button" class="btn btn--quiet" @click="preview(r)">Preview<span class="visually-hidden"> revision {{ r.rev }} (opens in a new tab)</span></button>
          <button v-if="i > 0" type="button" class="btn btn--quiet" :disabled="busy" @click="restore(r)">Restore<span class="visually-hidden"> revision {{ r.rev }}</span></button>
        </div>
      </li>
    </ol>
  </section>
</template>

<style scoped>
.revisions {
  list-style: none;
  margin: 0;
  padding: 0;
  max-height: 24rem;
  overflow-y: auto;
}
.revisions li {
  border-top: 1px solid var(--border);
  padding: 0.5rem 0;
}
.revisions li:first-child {
  border-top: 0;
}
.revisions__title {
  overflow-wrap: anywhere;
}
</style>
