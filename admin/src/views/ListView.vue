<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import { api, ApiError, type ObjectSummary, type Status } from '../api'
import { announce, typeById } from '../store'
import CommandActions from '../components/CommandActions.vue'

const props = defineProps<{ type: string }>()

const items = ref<ObjectSummary[]>([])
const next = ref<string | null>(null)
const total = ref<number | null>(null)
const q = ref('')
const status = ref<Status | ''>('')
const loading = ref(false)
const error = ref('')
/** Titles of referenced objects (e.g. parent pages), keyed by id. */
const refTitles = ref<Record<string, string>>({})

const info = computed(() => typeById(props.type))
const title = computed(() => info.value?.label.many ?? props.type)

const COLUMN_LABELS: Record<string, string> = {
  title: 'Title',
  status: 'Status',
  updated_at: 'Updated',
  published_at: 'Published',
  created_at: 'Created',
  parent: 'Parent',
  slug: 'Slug',
}
/** Columns from the schema's `admin.list_columns`; the title column always comes first. */
const columns = computed(() => {
  const cols = info.value?.admin?.list_columns?.length ? [...info.value.admin.list_columns] : ['title', 'status', 'updated_at']
  return ['title', ...cols.filter((c) => c !== 'title')]
})
const colLabel = (c: string) => COLUMN_LABELS[c] ?? c.replace(/_/g, ' ').replace(/^./, (x) => x.toUpperCase())

async function loadRefTitles() {
  // Parent pages: resolve ids to titles once per type (first 100 is enough for a label).
  const parentField = info.value?.fields.find((f) => f.name === 'parent' && f.type === 'ref' && f.to)
  if (!parentField?.to || !columns.value.includes('parent')) return
  try {
    const page = await api.listObjects(parentField.to, { limit: 100 })
    refTitles.value = Object.fromEntries(page.items.map((i) => [i.id, i.title || '(no title)']))
  } catch {
    /* labels fall back to "—" */
  }
}

async function load(cursor: string | null = null) {
  loading.value = true
  error.value = ''
  try {
    const page = await api.listObjects(props.type, { q: q.value.trim(), status: status.value, cursor, limit: 25 })
    items.value = cursor ? [...items.value, ...page.items] : page.items
    next.value = page.next_cursor
    total.value = page.total ?? null
    if (!cursor) announce(`${total.value ?? page.items.length} ${title.value.toLowerCase()} found`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the list.'
  } finally {
    loading.value = false
  }
}

watch(
  () => props.type,
  () => {
    q.value = ''
    status.value = ''
    refTitles.value = {}
    load()
    loadRefTitles()
  },
  { immediate: true },
)

function fmt(ts: unknown): string {
  if (!ts) return '—'
  const d = new Date(String(ts))
  return isNaN(d.getTime()) ? String(ts) : d.toLocaleString()
}

function cell(item: ObjectSummary, col: string): string {
  const v = (item as unknown as Record<string, unknown>)[col]
  if (col.endsWith('_at')) return fmt(v)
  if (col === 'parent') return v ? (refTitles.value[String(v)] ?? '—') : '—'
  return v === null || v === undefined || v === '' ? '—' : String(v)
}
</script>

<template>
  <div class="page-head">
    <h1>{{ title }}</h1>
    <RouterLink :to="`/content/${type}/new`" class="btn btn--primary">Add {{ info?.label.one ?? 'new' }}</RouterLink>
  </div>
  <form class="toolbar-row" role="search" @submit.prevent="load()">
    <div style="flex: 1; min-width: 200px">
      <label for="list-q">Search</label>
      <input id="list-q" v-model="q" type="search" />
    </div>
    <div>
      <label for="list-status">Status</label>
      <select id="list-status" v-model="status" @change="load()">
        <option value="">All (except trash)</option>
        <option value="published">Published</option>
        <option value="draft">Draft</option>
        <option value="scheduled">Scheduled</option>
        <option value="trash">Trash</option>
      </select>
    </div>
    <button type="submit" class="btn">Search</button>
  </form>
  <CommandActions :type="type" />
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
  <p v-if="total !== null" class="muted list-count">Showing {{ items.length }} of {{ total }}</p>
  <table class="list">
    <caption class="visually-hidden">{{ title }}</caption>
    <thead>
      <tr>
        <th v-for="c in columns" :key="c" scope="col">{{ colLabel(c) }}</th>
        <th scope="col"><span class="visually-hidden">Actions</span></th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="item in items" :key="item.id">
        <td v-for="c in columns" :key="c">
          <RouterLink v-if="c === 'title'" :to="`/content/${type}/${item.id}`">{{ item.title || '(no title)' }}</RouterLink>
          <span v-else-if="c === 'status'" :class="['badge', `badge--${item.status}`]">{{ item.status }}</span>
          <template v-else>{{ cell(item, c) }}</template>
        </td>
        <td><a v-if="item.url && item.status === 'published'" :href="item.url" target="_blank" rel="noopener">View<span class="visually-hidden"> {{ item.title }} (opens in a new tab)</span></a></td>
      </tr>
      <tr v-if="!loading && !items.length">
        <td :colspan="columns.length + 1" class="muted">Nothing here yet.</td>
      </tr>
    </tbody>
  </table>
  <div class="toolbar-row" style="margin-top: 1rem">
    <button v-if="next" type="button" class="btn" :disabled="loading" @click="load(next)">Load more</button>
    <span v-if="loading" class="muted">Loading…</span>
  </div>
</template>
