<script setup lang="ts">
// Categories and tags (E04-08): list terms as a tree, add, edit and delete them.
import { computed, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import { api, ApiError, type TermRow, type TypeInfo } from '../api'
import { announce, store } from '../store'

const props = defineProps<{ taxonomy?: string }>()

/** Used until GET /types answers with the real taxonomies. */
const FALLBACK: TypeInfo[] = [
  { id: 'core.category', label: { one: 'Category', many: 'Categories' }, kind: 'taxonomy', hierarchical: true, fields: [] },
  { id: 'core.tag', label: { one: 'Tag', many: 'Tags' }, kind: 'taxonomy', hierarchical: false, fields: [] },
]
const taxonomies = computed(() => {
  const found = store.types.filter((t) => t.kind === 'taxonomy')
  return found.length ? found : FALLBACK
})
const current = computed(() => taxonomies.value.find((t) => t.id === props.taxonomy) ?? taxonomies.value[0]!)
const hierarchical = computed(() => !!current.value.hierarchical)

const terms = ref<TermRow[]>([])
const loading = ref(false)
const error = ref('')
const fieldErrors = ref<Record<string, string>>({})
const saving = ref(false)

/** The term being edited, or null when the form adds a new one. */
const editing = ref<TermRow | null>(null)
const form = ref({ name: '', slug: '', description: '', parent_id: '' })

/** Terms in tree order with their depth (parents before children, by name). */
const tree = computed(() => {
  const byParent = new Map<string | null, TermRow[]>()
  const ids = new Set(terms.value.map((t) => t.id))
  for (const t of terms.value) {
    const key = t.parent_id && ids.has(t.parent_id) ? t.parent_id : null
    byParent.set(key, [...(byParent.get(key) ?? []), t])
  }
  const out: { term: TermRow; depth: number }[] = []
  const walk = (parent: string | null, depth: number) => {
    for (const t of (byParent.get(parent) ?? []).sort((a, b) => a.name.localeCompare(b.name))) {
      out.push({ term: t, depth })
      if (depth < 32) walk(t.id, depth + 1)
    }
  }
  walk(null, 0)
  return out
})

/** Ids of `id` and its descendants: not allowed as its parent. */
function descendants(id: string): Set<string> {
  const out = new Set([id])
  let grew = true
  while (grew) {
    grew = false
    for (const t of terms.value) {
      if (t.parent_id && out.has(t.parent_id) && !out.has(t.id)) {
        out.add(t.id)
        grew = true
      }
    }
  }
  return out
}
const parentOptions = computed(() => {
  const banned = editing.value ? descendants(editing.value.id) : new Set<string>()
  return tree.value.filter((r) => !banned.has(r.term.id))
})

async function load() {
  loading.value = true
  error.value = ''
  try {
    terms.value = (await api.terms(current.value.id)) as TermRow[]
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the terms.'
  } finally {
    loading.value = false
  }
}
watch(() => current.value.id, () => {
  cancelEdit()
  load()
}, { immediate: true })

function startEdit(t: TermRow) {
  editing.value = t
  form.value = { name: t.name, slug: t.slug, description: t.description ?? '', parent_id: t.parent_id ?? '' }
  fieldErrors.value = {}
  document.getElementById('term-name')?.focus()
}
function cancelEdit() {
  editing.value = null
  form.value = { name: '', slug: '', description: '', parent_id: '' }
  fieldErrors.value = {}
}

async function submit() {
  saving.value = true
  error.value = ''
  fieldErrors.value = {}
  const body = {
    name: form.value.name,
    slug: form.value.slug,
    description: form.value.description,
    ...(hierarchical.value ? { parent_id: form.value.parent_id || null } : {}),
  }
  try {
    if (editing.value) {
      const t = await api.updateTerm(current.value.id, editing.value.id, body)
      announce(`Saved ${t.name}.`)
    } else {
      const t = await api.createTerm(current.value.id, body)
      announce(`Added ${t.name}.`)
    }
    cancelEdit()
    await load()
  } catch (e) {
    if (e instanceof ApiError) {
      error.value = e.message
      fieldErrors.value = e.fields ?? (e.status === 409 ? { slug: e.message } : {})
      announce(`Not saved: ${e.message}`)
    } else {
      error.value = 'Could not reach the server.'
    }
  } finally {
    saving.value = false
  }
}

async function remove(t: TermRow) {
  if (!window.confirm(`Delete “${t.name}”? Items keep existing but lose this ${current.value.label.one.toLowerCase()}.`)) return
  try {
    await api.deleteTerm(current.value.id, t.id)
    announce(`Deleted ${t.name}.`)
    if (editing.value?.id === t.id) cancelEdit()
    await load()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not delete it.'
  }
}

const one = computed(() => current.value.label.one.toLowerCase())
</script>

<template>
  <div class="page-head">
    <h1>{{ current.label.many }}</h1>
  </div>
  <nav aria-label="Taxonomies" class="toolbar-row">
    <RouterLink
      v-for="t in taxonomies"
      :key="t.id"
      :to="`/taxonomies/${t.id}`"
      class="btn"
      :class="{ 'btn--primary': t.id === current.id }"
      :aria-current="t.id === current.id ? 'page' : undefined"
    >{{ t.label.many }}</RouterLink>
  </nav>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

  <div class="grid-2">
    <div>
      <table class="list">
        <caption class="visually-hidden">{{ current.label.many }}</caption>
        <thead>
          <tr>
            <th scope="col">Name</th>
            <th scope="col">Slug</th>
            <th scope="col">Items</th>
            <th scope="col"><span class="visually-hidden">Actions</span></th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="{ term, depth } in tree" :key="term.id">
            <td :style="{ paddingLeft: `${0.5 + depth * 1.25}rem` }">
              <span v-if="depth" aria-hidden="true">— </span>{{ term.name }}
              <span v-if="depth" class="visually-hidden"> (level {{ depth + 1 }})</span>
            </td>
            <td><code>{{ term.slug }}</code></td>
            <td>{{ term.count ?? 0 }}</td>
            <td class="toolbar-row" style="margin: 0">
              <button type="button" class="btn btn--quiet" @click="startEdit(term)">Edit<span class="visually-hidden"> {{ term.name }}</span></button>
              <button type="button" class="btn btn--quiet btn--danger" @click="remove(term)">Delete<span class="visually-hidden"> {{ term.name }}</span></button>
              <a v-if="term.path" :href="term.path" target="_blank" rel="noopener">View<span class="visually-hidden"> {{ term.name }} (opens in a new tab)</span></a>
            </td>
          </tr>
          <tr v-if="!loading && !tree.length">
            <td colspan="4" class="muted">No {{ current.label.many.toLowerCase() }} yet.</td>
          </tr>
        </tbody>
      </table>
      <p v-if="loading" class="muted">Loading…</p>
    </div>

    <form class="card stack" novalidate @submit.prevent="submit">
      <h2 style="margin-top: 0">{{ editing ? `Edit ${one}` : `Add ${one}` }}</h2>
      <div class="field">
        <label for="term-name">Name</label>
        <input id="term-name" v-model="form.name" type="text" required :aria-invalid="!!fieldErrors.name" :aria-describedby="fieldErrors.name ? 'term-name-err' : undefined" />
        <p v-if="fieldErrors.name" id="term-name-err" class="field__error">{{ fieldErrors.name }}</p>
      </div>
      <div class="field">
        <label for="term-slug">Slug</label>
        <input id="term-slug" v-model="form.slug" type="text" aria-describedby="term-slug-hint" :aria-invalid="!!fieldErrors.slug" />
        <p id="term-slug-hint" class="field__hint">Leave empty to generate from the name. Changing it redirects the old address.</p>
        <p v-if="fieldErrors.slug" class="field__error">{{ fieldErrors.slug }}</p>
      </div>
      <div v-if="hierarchical" class="field">
        <label for="term-parent">Parent</label>
        <select id="term-parent" v-model="form.parent_id" :aria-invalid="!!fieldErrors.parent_id" :aria-describedby="fieldErrors.parent_id ? 'term-parent-err' : undefined">
          <option value="">(none)</option>
          <option v-for="o in parentOptions" :key="o.term.id" :value="o.term.id">{{ '— '.repeat(o.depth) }}{{ o.term.name }}</option>
        </select>
        <p v-if="fieldErrors.parent_id" id="term-parent-err" class="field__error">{{ fieldErrors.parent_id }}</p>
      </div>
      <div class="field">
        <label for="term-description">Description</label>
        <textarea id="term-description" v-model="form.description" rows="3"></textarea>
      </div>
      <div class="toolbar-row" style="margin: 0">
        <button type="submit" class="btn btn--primary" :disabled="saving">{{ editing ? 'Save' : `Add ${one}` }}</button>
        <button v-if="editing" type="button" class="btn" @click="cancelEdit">Cancel</button>
      </div>
    </form>
  </div>
</template>
