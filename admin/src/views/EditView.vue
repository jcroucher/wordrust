<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { onBeforeRouteLeave, onBeforeRouteUpdate, useRouter } from 'vue-router'
import type { JSONContent } from '@tiptap/core'
import { api, ApiError, mediaUrl, missingAlt, type Autosave, type FieldDef, type Media, type ObjectRecord, type ObjectSummary, type Status, type Term } from '../api'
import { announce, store, typeById } from '../store'
import RichTextEditor from '../editor/RichTextEditor.vue'
import MediaPicker from '../components/MediaPicker.vue'
import RevisionsPanel from '../components/RevisionsPanel.vue'
import CommandActions from '../components/CommandActions.vue'
import SectionsEditor from '../components/SectionsEditor.vue'
import { EMPTY_DOC, toDoc } from '../editor/extensions'

const props = defineProps<{ type: string; id: string | null }>()
const router = useRouter()

const info = computed(() => typeById(props.type))
const fields = computed<FieldDef[]>(() => info.value?.fields ?? [{ name: 'title', type: 'text' }, { name: 'body', type: 'richtext' }])

const SIDEBAR = new Set(['slug', 'parent', 'menu_order', 'template', 'sticky', 'featured_image', 'categories', 'tags'])
const SEO = new Set(['seo_title', 'seo_description', 'noindex', 'og_image'])
const mainFields = computed(() => fields.value.filter((f) => !SIDEBAR.has(f.name) && !SEO.has(f.name) && f.name !== 'title'))
const sideFields = computed(() => fields.value.filter((f) => SIDEBAR.has(f.name)))
const seoFields = computed(() => fields.value.filter((f) => SEO.has(f.name)))
const hasTitle = computed(() => fields.value.some((f) => f.name === 'title'))

const values = ref<Record<string, any>>({})
const status = ref<Status>('draft')
const publishedAt = ref('')
const record = ref<ObjectRecord | null>(null)
const loading = ref(false)
const saving = ref(false)
const error = ref('')
const conflict = ref(false)
const saved = ref('')
const fieldErrors = ref<Record<string, string>>({})
/** True once the user changes anything since the last load or save. */
const dirty = ref(false)
const templates = ref<string[]>([])
const newTerm = ref<Record<string, string>>({})
const canCreateTerms = computed(() => store.user?.role === 'admin' || store.user?.role === 'editor')

const LEAVE_MESSAGE = 'You have unsaved changes. Leave this page and lose them?'
function confirmLeave(): boolean {
  return !dirty.value || window.confirm(LEAVE_MESSAGE)
}
onBeforeRouteLeave(() => confirmLeave())
// Moving to another item reuses this component, so guard that too.
onBeforeRouteUpdate(() => confirmLeave())
function onBeforeUnload(e: BeforeUnloadEvent) {
  if (!dirty.value) return
  e.preventDefault()
  e.returnValue = ''
}
onMounted(() => window.addEventListener('beforeunload', onBeforeUnload))
onBeforeUnmount(() => window.removeEventListener('beforeunload', onBeforeUnload))

// Autosave (E03-11): while there are unsaved edits to an existing item, keep a
// per-user copy on the server every 30 s. It never changes the item itself.
const AUTOSAVE_MS = 30_000
/** An autosave newer than the loaded item, offered for restore. */
const pendingAutosave = ref<Autosave | null>(null)
const autosavedAt = ref('')
let autosaveTimer: ReturnType<typeof setInterval> | undefined
async function autosave() {
  if (!dirty.value || !record.value || saving.value) return
  try {
    const a = await api.putAutosave(props.type, record.value.id, record.value.version, fieldValues())
    autosavedAt.value = new Date(a.updated_at).toLocaleTimeString()
  } catch {
    // Autosave is best effort; the editor keeps the edits either way.
  }
}
onMounted(() => (autosaveTimer = setInterval(autosave, AUTOSAVE_MS)))
onBeforeUnmount(() => clearInterval(autosaveTimer))

async function checkAutosave(rec: ObjectRecord) {
  pendingAutosave.value = null
  const a = await api.getAutosave(props.type, rec.id).catch(() => null)
  if (a && (!rec.updated_at || new Date(a.updated_at) > new Date(String(rec.updated_at)))) pendingAutosave.value = a
}
function applyAutosave() {
  const a = pendingAutosave.value
  if (!a) return
  for (const f of fields.value) {
    if (f.name in a.data) values.value[f.name] = f.type === 'richtext' ? toDoc(a.data[f.name]) : a.data[f.name]
  }
  dirty.value = true
  pendingAutosave.value = null
  announce('Autosaved changes restored. Save to keep them.')
}
async function discardAutosave() {
  pendingAutosave.value = null
  if (record.value) await api.deleteAutosave(props.type, record.value.id).catch(() => undefined)
}

const previewError = ref('')
async function openPreview() {
  if (!record.value) return
  previewError.value = ''
  // Open the window first so pop-up blockers allow it, then point it at the link.
  const win = window.open('', '_blank')
  try {
    const link = await api.previewObject(props.type, record.value.id)
    if (win) {
      win.opener = null
      win.location.href = link.url
    } else window.open(link.url, '_blank', 'noopener')
  } catch (e) {
    win?.close()
    previewError.value = e instanceof ApiError ? e.message : 'Could not open the preview.'
  }
}

function onRestored(rec: ObjectRecord) {
  record.value = rec
  initValues(rec)
  saved.value = 'Restored.'
}

// Lookups for ref/terms fields.
const refOptions = ref<Record<string, ObjectSummary[]>>({})
const termOptions = ref<Record<string, Term[]>>({})
const mediaCache = ref<Record<string, Media>>({})
const pickerFor = ref<string | null>(null)

function label(f: FieldDef): string {
  if (f.label) return f.label
  const special: Record<string, string> = {
    seo_title: 'SEO title',
    seo_description: 'SEO description',
    menu_order: 'Order',
    featured_image: 'Featured image',
    noindex: 'Hide from search engines (noindex)',
    og_image: 'Share image',
    sticky: 'Stick to the top of post lists',
  }
  return special[f.name] ?? f.name.replace(/_/g, ' ').replace(/^./, (c) => c.toUpperCase())
}

function initValues(rec: ObjectRecord | null) {
  const v: Record<string, unknown> = {}
  for (const f of fields.value) {
    const raw = rec?.[f.name]
    if (f.type === 'richtext') v[f.name] = rec ? toDoc(raw) : EMPTY_DOC
    else if (f.type === 'terms') v[f.name] = Array.isArray(raw) ? [...raw] : []
    else if (f.type === 'bool') v[f.name] = !!raw
    else if (f.widget === 'sections') v[f.name] = Array.isArray(raw) ? raw : []
    else v[f.name] = raw ?? (f.type === 'int' ? null : '')
  }
  values.value = v
  status.value = (rec?.status as Status) ?? 'draft'
  publishedAt.value = rec?.published_at ? toLocalInput(String(rec.published_at)) : ''
  dirty.value = false
}

/** ISO timestamp → the local `YYYY-MM-DDTHH:mm` a datetime-local input expects. */
function toLocalInput(iso: string): string {
  const d = new Date(iso)
  if (isNaN(d.getTime())) return ''
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`
}

/** Plain text fields with a large `max` (excerpt, SEO description) get a textarea. */
function isLongText(f: FieldDef): boolean {
  return f.widget === 'textarea' || f.type === 'textarea' || (f.type === 'text' && (f.max ?? 0) > 300)
}

async function loadLookups() {
  for (const f of fields.value) {
    if (f.type === 'ref' && f.to && f.to !== 'core.media' && !refOptions.value[f.name]) {
      api.listObjects(f.to, { limit: 100 }).then(
        (p) => (refOptions.value = { ...refOptions.value, [f.name]: p.items.filter((i) => i.id !== props.id) }),
        () => undefined,
      )
    }
    if (f.type === 'terms' && f.taxonomy && !termOptions.value[f.name]) {
      api.terms(f.taxonomy).then(
        (t) => (termOptions.value = { ...termOptions.value, [f.name]: t }),
        () => undefined,
      )
    }
    if (f.type === 'ref' && f.to === 'core.media' && values.value[f.name]) {
      const id = String(values.value[f.name])
      if (!mediaCache.value[id]) {
        api.getMedia(id).then(
          (m) => (mediaCache.value = { ...mediaCache.value, [id]: m }),
          () => undefined,
        )
      }
    }
    if (f.name === 'template' && !templates.value.length) {
      api.templates(props.type).then(
        (t) => (templates.value = t),
        () => undefined,
      )
    }
  }
}

async function addTerm(field: FieldDef) {
  const name = (newTerm.value[field.name] ?? '').trim()
  if (!name || !field.taxonomy) return
  try {
    const t = await api.createTerm(field.taxonomy, { name })
    termOptions.value = { ...termOptions.value, [field.name]: [...(termOptions.value[field.name] ?? []), t] }
    toggleTerm(field.name, t.id, true)
    newTerm.value = { ...newTerm.value, [field.name]: '' }
    announce(`Added ${t.name}.`)
  } catch (e) {
    fieldErrors.value = { ...fieldErrors.value, [field.name]: e instanceof ApiError ? e.message : 'Could not add it.' }
  }
}

async function load() {
  // After creating, the URL switches from /new to the new id. We already hold that record,
  // so keep it (and the "Saved." message) instead of reloading.
  if (props.id && record.value?.id === props.id) return
  error.value = ''
  conflict.value = false
  saved.value = ''
  fieldErrors.value = {}
  if (!props.id) {
    record.value = null
    initValues(null)
    loadLookups()
    return
  }
  loading.value = true
  try {
    const rec = await api.getObject(props.type, props.id)
    record.value = rec
    initValues(rec)
    loadLookups()
    checkAutosave(rec)
  } catch (e) {
    error.value = e instanceof ApiError && e.status === 404 ? 'This item does not exist (it may have been deleted).' : e instanceof ApiError ? e.message : 'Could not load this item.'
  } finally {
    loading.value = false
  }
}

watch(() => [props.type, props.id], load, { immediate: true })

/** The field values as the API takes them. */
function fieldValues(): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const f of fields.value) {
    let v = values.value[f.name]
    if (f.type === 'int') v = v === '' || v === null || v === undefined ? null : Number(v)
    if ((f.type === 'ref' || f.name === 'template') && v === '') v = null
    out[f.name] = v
  }
  return out
}

function payload(nextStatus: Status): Record<string, unknown> {
  const out = fieldValues()
  out.status = nextStatus
  if (nextStatus === 'scheduled' && publishedAt.value) out.published_at = new Date(publishedAt.value).toISOString()
  return out
}

async function save(nextStatus: Status = status.value) {
  saving.value = true
  error.value = ''
  conflict.value = false
  fieldErrors.value = {}
  try {
    const body = payload(nextStatus)
    if (!record.value) {
      const rec = await api.createObject(props.type, body)
      record.value = rec
      status.value = rec.status
      dirty.value = false
      announce('Saved.')
      saved.value = 'Saved.'
      await router.replace(`/content/${props.type}/${rec.id}`)
      return
    }
    const wasPublished = record.value.status === 'published'
    const rec = await api.updateObject(props.type, record.value.id, record.value.version, body)
    record.value = rec
    status.value = rec.status
    dirty.value = false
    // "Published." only when this save made it public; later saves of a live item say "Saved.".
    pendingAutosave.value = null
    const msg = rec.status === 'published' && !wasPublished ? 'Published.' : rec.status === 'scheduled' ? 'Scheduled.' : 'Saved.'
    saved.value = msg
    announce(msg)
  } catch (e) {
    if (e instanceof ApiError && e.isSlugConflict) {
      error.value = e.message
      fieldErrors.value = { slug: e.message }
      announce(`Not saved: ${e.message}`)
    } else if (e instanceof ApiError && e.isConflict) {
      conflict.value = true
      announce('Not saved: someone else changed this item.')
    } else if (e instanceof ApiError) {
      error.value = e.message
      fieldErrors.value = e.fields ?? {}
      announce(`Not saved: ${e.message}`)
    } else {
      error.value = 'Could not reach the server. Your changes are still here; try again.'
      announce('Not saved.')
    }
  } finally {
    saving.value = false
  }
}

async function trash() {
  if (!record.value) return
  try {
    await api.trashObject(props.type, record.value.id)
    dirty.value = false
    announce('Moved to trash.')
    await router.push(`/content/${props.type}`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not move to trash.'
  }
}

function setMedia(field: string, items: Media[]) {
  pickerFor.value = null
  const m = items[0]
  if (!m) return
  mediaCache.value = { ...mediaCache.value, [m.id]: m }
  values.value[field] = m.id
  dirty.value = true
}

function toggleTerm(field: string, id: string, on: boolean) {
  const cur = (values.value[field] as string[]) ?? []
  values.value[field] = on ? [...new Set([...cur, id])] : cur.filter((x) => x !== id)
  dirty.value = true
}

function setBody(name: string, doc: JSONContent) {
  values.value[name] = doc
  dirty.value = true
}

const heading = computed(() => `${props.id ? 'Edit' : 'Add'} ${(info.value?.label.one ?? 'item').toLowerCase()}`)
const publicUrl = computed(() => (record.value?.status === 'published' ? record.value.url : null))
const fid = (name: string) => `f-${name}`
</script>

<template>
  <div class="page-head">
    <h1>{{ heading }}</h1>
    <div class="toolbar-row" style="margin: 0">
      <button v-if="record && record.status !== 'trash'" type="button" class="btn" @click="openPreview">Preview<span class="visually-hidden"> (opens in a new tab)</span></button>
      <a v-if="publicUrl" :href="publicUrl" target="_blank" rel="noopener" class="btn">View<span class="visually-hidden"> (opens in a new tab)</span></a>
    </div>
  </div>
  <p v-if="previewError" class="alert alert--error" role="alert">{{ previewError }}</p>
  <div v-if="pendingAutosave" class="alert alert--warning" role="status">
    You have autosaved changes from {{ new Date(pendingAutosave.updated_at).toLocaleString() }} that weren’t saved.
    <div class="toolbar-row" style="margin: 0.5rem 0 0">
      <button type="button" class="btn" @click="applyAutosave">Restore autosave</button>
      <button type="button" class="btn btn--quiet" @click="discardAutosave">Discard</button>
    </div>
  </div>

  <div v-if="conflict" class="alert alert--error" role="alert">
    <strong>Not saved: someone else changed this item since you opened it.</strong>
    Copy any changes you want to keep, then reload to get the latest version.
    <div style="margin-top: 0.5rem"><button type="button" class="btn" @click="load">Reload latest version</button></div>
  </div>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
  <p v-if="saved && !error && !conflict" class="alert alert--success">{{ saved }}</p>
  <p v-if="loading" class="muted">Loading…</p>

  <form v-else class="grid-2" novalidate @submit.prevent="save()" @input="dirty = true" @change="dirty = true">
    <div class="stack">
      <div v-if="hasTitle" class="field">
        <label :for="fid('title')">Title</label>
        <input :id="fid('title')" v-model="values.title" type="text" class="title-input" required :aria-invalid="!!fieldErrors.title" :aria-describedby="fieldErrors.title ? fid('title') + '-err' : undefined" />
        <p v-if="fieldErrors.title" :id="fid('title') + '-err'" class="field__error">{{ fieldErrors.title }}</p>
      </div>

      <template v-for="f in mainFields" :key="f.name">
        <RichTextEditor v-if="f.type === 'richtext'" :id="fid(f.name)" :label="label(f)" :model-value="values[f.name]" @update:model-value="setBody(f.name, $event)" />
        <div v-else-if="isLongText(f)" class="field">
          <label :for="fid(f.name)">{{ label(f) }}</label>
          <textarea :id="fid(f.name)" v-model="values[f.name]"></textarea>
          <p v-if="fieldErrors[f.name]" class="field__error">{{ fieldErrors[f.name] }}</p>
        </div>
        <div v-else-if="f.type === 'bool'" class="field">
          <label class="check"><input v-model="values[f.name]" type="checkbox" /> {{ label(f) }}</label>
        </div>
        <div v-else-if="f.type === 'int'" class="field">
          <label :for="fid(f.name)">{{ label(f) }}</label>
          <input :id="fid(f.name)" v-model="values[f.name]" type="number" />
        </div>
        <div v-else-if="f.type === 'datetime'" class="field">
          <label :for="fid(f.name)">{{ label(f) }}</label>
          <input :id="fid(f.name)" v-model="values[f.name]" type="datetime-local" />
        </div>
        <SectionsEditor
          v-else-if="f.widget === 'sections'"
          :id="fid(f.name)"
          :label="label(f)"
          :help="f.help"
          :error="fieldErrors[f.name]"
          :model-value="values[f.name]"
          @update:model-value="values[f.name] = $event; dirty = true"
        />
        <div v-else-if="f.type === 'json'" class="field">
          <span class="label" style="font-weight: 600">{{ label(f) }}</span>
          <p class="muted">Not editable here.</p>
        </div>
        <div v-else class="field">
          <label :for="fid(f.name)">{{ label(f) }}</label>
          <input :id="fid(f.name)" v-model="values[f.name]" type="text" />
          <p v-if="fieldErrors[f.name]" class="field__error">{{ fieldErrors[f.name] }}</p>
        </div>
      </template>

      <fieldset v-if="seoFields.length" class="card">
        <legend>Search engines</legend>
        <div v-for="f in seoFields" :key="f.name" class="field">
          <label v-if="f.type === 'bool'" class="check"><input :id="fid(f.name)" v-model="values[f.name]" type="checkbox" /> {{ label(f) }}</label>
          <template v-else-if="f.type === 'ref' && f.to === 'core.media'">
            <span :id="fid(f.name) + '-label'" style="display: block; font-weight: 600; margin-bottom: 0.25rem">{{ label(f) }}</span>
            <img
              v-if="values[f.name] && mediaCache[String(values[f.name])]"
              :src="mediaUrl(mediaCache[String(values[f.name])]!)"
              :alt="mediaCache[String(values[f.name])]!.alt ?? ''"
              style="max-width: 12rem; border-radius: 4px"
            />
            <p v-else-if="!values[f.name]" class="field__hint">Defaults to the featured image.</p>
            <div class="toolbar-row" style="margin: 0.25rem 0 0">
              <button type="button" class="btn" :aria-describedby="fid(f.name) + '-label'" @click="pickerFor = f.name">{{ values[f.name] ? 'Replace' : 'Choose image' }}</button>
              <button v-if="values[f.name]" type="button" class="btn btn--quiet" :aria-describedby="fid(f.name) + '-label'" @click="values[f.name] = null; dirty = true">Remove</button>
            </div>
          </template>
          <template v-else>
            <label :for="fid(f.name)">{{ label(f) }}</label>
            <textarea v-if="isLongText(f)" :id="fid(f.name)" v-model="values[f.name]" rows="2"></textarea>
            <input v-else :id="fid(f.name)" v-model="values[f.name]" type="text" />
          </template>
          <p v-if="fieldErrors[f.name]" class="field__error">{{ fieldErrors[f.name] }}</p>
        </div>
      </fieldset>
    </div>

    <aside class="stack" aria-label="Publishing and settings">
      <div class="card">
        <div class="field">
          <label for="f-status">Status</label>
          <select id="f-status" v-model="status">
            <option value="draft">Draft</option>
            <option value="published">Published</option>
            <option value="scheduled">Scheduled</option>
            <option v-if="record?.status === 'trash'" value="trash">Trash</option>
          </select>
        </div>
        <div v-if="status === 'scheduled'" class="field">
          <label for="f-published-at">Publish at</label>
          <input id="f-published-at" v-model="publishedAt" type="datetime-local" />
        </div>
        <div class="toolbar-row" style="margin: 0">
          <button type="submit" class="btn" :disabled="saving">{{ saving ? 'Saving…' : status === 'draft' ? 'Save draft' : 'Save' }}</button>
          <button v-if="status !== 'published'" type="button" class="btn btn--primary" :disabled="saving" @click="save('published')">Publish</button>
        </div>
        <p v-if="record?.updated_at" class="field__hint">Last saved {{ new Date(String(record.updated_at)).toLocaleString() }}</p>
        <p v-if="autosavedAt && dirty" class="field__hint">Autosaved at {{ autosavedAt }}</p>
        <button v-if="record && record.status !== 'trash'" type="button" class="btn btn--quiet btn--danger" style="margin-top: 0.5rem" @click="trash">Move to trash</button>
        <button v-else-if="record" type="button" class="btn" style="margin-top: 0.5rem" :disabled="saving" @click="save('draft')">Restore as draft</button>
      </div>

      <div v-if="sideFields.length" class="card">
        <template v-for="f in sideFields" :key="f.name">
          <div v-if="f.type === 'ref' && f.to === 'core.media'" class="field">
            <span :id="fid(f.name) + '-label'" style="display: block; font-weight: 600; margin-bottom: 0.25rem">{{ label(f) }}</span>
            <template v-if="values[f.name]">
              <img
                v-if="mediaCache[String(values[f.name])]"
                :src="mediaUrl(mediaCache[String(values[f.name])]!)"
                :alt="mediaCache[String(values[f.name])]!.alt ?? ''"
                style="max-width: 100%; border-radius: 4px"
              />
              <p v-else class="muted">Image selected.</p>
              <p v-if="missingAlt(mediaCache[String(values[f.name])])" class="alert alert--warning" data-testid="alt-warning">
                This image has no alt text. Add it in Media so screen reader users know what it shows.
              </p>
            </template>
            <div class="toolbar-row" style="margin: 0.25rem 0 0">
              <button type="button" class="btn" :aria-describedby="fid(f.name) + '-label'" @click="pickerFor = f.name">{{ values[f.name] ? 'Replace' : 'Choose image' }}</button>
              <button v-if="values[f.name]" type="button" class="btn btn--quiet" @click="values[f.name] = null">Remove</button>
            </div>
          </div>
          <div v-else-if="f.type === 'ref'" class="field">
            <label :for="fid(f.name)">{{ label(f) }}</label>
            <select :id="fid(f.name)" v-model="values[f.name]">
              <option :value="null">(none)</option>
              <option v-for="o in refOptions[f.name] ?? []" :key="o.id" :value="o.id">{{ o.title || '(no title)' }}</option>
            </select>
          </div>
          <fieldset v-else-if="f.type === 'terms'" class="field" style="border: 0; padding: 0; margin: 0 0 1rem">
            <legend style="font-weight: 600">{{ label(f) }}</legend>
            <p v-if="!(termOptions[f.name] ?? []).length" class="muted">None yet.</p>
            <label v-for="t in termOptions[f.name] ?? []" :key="t.id" class="check">
              <input
                type="checkbox"
                :checked="((values[f.name] as string[]) ?? []).includes(t.id)"
                @change="toggleTerm(f.name, t.id, ($event.target as HTMLInputElement).checked)"
              />
              {{ t.name }}
            </label>
            <div v-if="canCreateTerms" class="term-add">
              <label :for="fid(f.name) + '-new'" class="visually-hidden">New {{ label(f).toLowerCase() }} name</label>
              <input :id="fid(f.name) + '-new'" v-model="newTerm[f.name]" type="text" :placeholder="`New ${label(f).toLowerCase().replace(/ies$/, 'y').replace(/s$/, '')}`" @keydown.enter.prevent="addTerm(f)" @input.stop @change.stop />
              <button type="button" class="btn" @click="addTerm(f)">Add</button>
            </div>
            <p v-if="fieldErrors[f.name]" class="field__error">{{ fieldErrors[f.name] }}</p>
          </fieldset>
          <div v-else-if="f.type === 'int'" class="field">
            <label :for="fid(f.name)">{{ label(f) }}</label>
            <input :id="fid(f.name)" v-model="values[f.name]" type="number" />
          </div>
          <div v-else-if="f.type === 'bool'" class="field">
            <label class="check"><input :id="fid(f.name)" v-model="values[f.name]" type="checkbox" /> {{ label(f) }}</label>
          </div>
          <div v-else-if="f.name === 'template' && templates.length" class="field">
            <label :for="fid(f.name)">{{ label(f) }}</label>
            <select :id="fid(f.name)" v-model="values[f.name]">
              <option value="">Default</option>
              <option v-for="t in templates.filter((x) => x !== 'default')" :key="t" :value="t">{{ t }}</option>
              <option v-if="values[f.name] && !templates.includes(String(values[f.name]))" :value="values[f.name]">{{ values[f.name] }} (not in this theme)</option>
            </select>
          </div>
          <div v-else class="field">
            <label :for="fid(f.name)">{{ label(f) }}</label>
            <input :id="fid(f.name)" v-model="values[f.name]" type="text" :aria-invalid="!!fieldErrors[f.name]" :aria-describedby="[f.name === 'slug' ? 'slug-hint' : '', fieldErrors[f.name] ? fid(f.name) + '-err' : ''].join(' ').trim() || undefined" />
            <p v-if="f.name === 'slug'" id="slug-hint" class="field__hint">Leave empty to generate from the title.</p>
            <p v-if="fieldErrors[f.name]" :id="fid(f.name) + '-err'" class="field__error">{{ fieldErrors[f.name] }}</p>
          </div>
        </template>
      </div>

      <RevisionsPanel v-if="record" :type="type" :id="record.id" :version="record.version" :dirty="dirty" @restored="onRestored" @conflict="conflict = true" />
    </aside>
  </form>

  <CommandActions v-if="record && !loading" :type="type" :object-id="record.id" />

  <MediaPicker v-if="pickerFor" title="Choose an image" @select="setMedia(pickerFor!, $event)" @close="pickerFor = null" />
</template>

<style scoped>
.title-input {
  font-size: 1.35rem;
  font-weight: 600;
}
.term-add {
  display: flex;
  gap: 0.5rem;
  margin-top: 0.5rem;
}
.term-add input {
  flex: 1;
  min-width: 0;
}
fieldset.card legend {
  font-weight: 600;
  padding: 0 0.25rem;
}
</style>
