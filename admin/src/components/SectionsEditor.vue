<script setup lang="ts">
// The section-list body editor (E04-04): add, reorder and remove a page's
// sections, each with a settings form generated from the theme's section
// schema (GET /appearance/sections). Everything works from the keyboard:
// "Move up/down" buttons instead of drag and drop, focus follows the moved
// section, and every change is announced.
import { computed, nextTick, onMounted, ref } from 'vue'
import type { JSONContent } from '@tiptap/core'
import { api, ApiError, type SectionSetting, type SectionType } from '../api'
import type { PageSection } from '../generated/types'
import { announce } from '../store'
import RichTextEditor from '../editor/RichTextEditor.vue'

const props = defineProps<{
  modelValue: PageSection[] | null | undefined
  id: string
  label: string
  help?: string
  error?: string
}>()
const emit = defineEmits<{ 'update:modelValue': [sections: PageSection[]] }>()

const types = ref<SectionType[]>([])
const colors = ref<string[]>([])
const loadError = ref('')
const loaded = ref(false)
const toAdd = ref('')
/** Section ids whose settings are shown. */
const open = ref<Set<string>>(new Set())

onMounted(async () => {
  try {
    const list = await api.pageSections()
    types.value = list.items
    colors.value = list.colors
    toAdd.value = list.items[0]?.type ?? ''
  } catch (e) {
    loadError.value = e instanceof ApiError ? e.message : 'Could not load the theme’s sections.'
  } finally {
    loaded.value = true
  }
})

const sections = computed<PageSection[]>(() => (Array.isArray(props.modelValue) ? props.modelValue : []))
const typeOf = (kind: string) => types.value.find((t) => t.type === kind)
const nameOf = (s: PageSection) => typeOf(s.type)?.name ?? s.type
const helpId = computed(() => `${props.id}-help`)
const errId = computed(() => `${props.id}-err`)
const headingId = (s: PageSection) => `${props.id}-${s.id}-h`
const panelId = (s: PageSection) => `${props.id}-${s.id}-settings`
const inputId = (s: PageSection, key: string) => `${props.id}-${s.id}-${key}`

/** A short description of a section for its heading: its heading setting, if any. */
function summary(s: PageSection): string {
  const h = s.settings?.heading
  return typeof h === 'string' && h.trim() ? h.trim() : ''
}

function update(next: PageSection[]) {
  emit('update:modelValue', next)
}

function newId(kind: string): string {
  const base = kind.replace(/[^a-z0-9-]/g, '-').replace(/^-+/, '').slice(0, 56) || 'section'
  const taken = new Set(sections.value.map((s) => s.id))
  let n = 1
  while (taken.has(`${base}-${n}`)) n++
  return `${base}-${n}`
}

async function focusEl(id: string) {
  await nextTick()
  document.getElementById(id)?.focus()
}

async function add() {
  const t = typeOf(toAdd.value)
  if (!t) return
  const s: PageSection = { id: newId(t.type), type: t.type, settings: {} }
  update([...sections.value, s])
  open.value = new Set([...open.value, s.id])
  announce(`Added ${t.name} as section ${sections.value.length + 1}.`)
  await focusEl(headingId(s))
}

async function move(index: number, delta: -1 | 1, which: 'up' | 'down') {
  const to = index + delta
  if (to < 0 || to >= sections.value.length) return
  const next = [...sections.value]
  const [s] = next.splice(index, 1)
  next.splice(to, 0, s!)
  update(next)
  announce(`Moved ${nameOf(s!)} to position ${to + 1} of ${next.length}.`)
  // Keep focus on the same button; at either end, on the other one.
  const atEnd = which === 'up' ? to === 0 : to === next.length - 1
  await focusEl(`${props.id}-${s!.id}-${atEnd ? (which === 'up' ? 'down' : 'up') : which}`)
}

async function remove(index: number) {
  const s = sections.value[index]
  if (!s) return
  const next = sections.value.filter((_, i) => i !== index)
  update(next)
  announce(`Removed ${nameOf(s)}. ${next.length} section${next.length === 1 ? '' : 's'} left.`)
  const neighbour = next[index] ?? next[index - 1]
  await focusEl(neighbour ? headingId(neighbour) : `${props.id}-add`)
}

function toggle(s: PageSection) {
  const next = new Set(open.value)
  if (next.has(s.id)) next.delete(s.id)
  else next.add(s.id)
  open.value = next
}

function valueOf(s: PageSection, f: SectionSetting): unknown {
  const v = s.settings?.[f.key]
  return v === undefined ? f.default ?? (f.type === 'bool' ? false : f.type === 'richtext' ? null : '') : v
}

function setValue(index: number, key: string, value: unknown) {
  const next = sections.value.map((s, i) => (i === index ? { ...s, settings: { ...(s.settings ?? {}), [key]: value } } : s))
  update(next)
}

function onNumber(index: number, key: string, raw: string) {
  setValue(index, key, raw === '' ? null : Number(raw))
}

function onRich(index: number, key: string, doc: JSONContent) {
  setValue(index, key, doc)
}
</script>

<template>
  <fieldset class="sections-editor" :aria-describedby="[help ? helpId : '', error ? errId : ''].join(' ').trim() || undefined">
    <legend>{{ label }}</legend>
    <p v-if="help" :id="helpId" class="field__hint">{{ help }}</p>
    <p v-if="loadError" class="alert alert--error" role="alert">{{ loadError }}</p>

    <p v-if="!sections.length" class="muted">No sections: the page shows its rich-text body.</p>
    <ol v-else class="sections-list">
      <li v-for="(s, i) in sections" :key="s.id" class="sections-item" :data-section="s.type">
        <div class="sections-item__head">
          <h3 :id="headingId(s)" tabindex="-1" class="sections-item__title">
            <span class="visually-hidden">Section </span>{{ i + 1 }}. {{ nameOf(s) }}<span v-if="summary(s)" class="muted">: {{ summary(s) }}</span>
          </h3>
          <div class="toolbar-row sections-item__actions">
            <button
              :id="`${id}-${s.id}-toggle`"
              type="button"
              class="btn"
              :aria-expanded="open.has(s.id)"
              :aria-controls="panelId(s)"
              :aria-describedby="headingId(s)"
              @click="toggle(s)"
            >
              {{ open.has(s.id) ? 'Hide settings' : 'Edit settings' }}
            </button>
            <button :id="`${id}-${s.id}-up`" type="button" class="btn" :disabled="i === 0" :aria-describedby="headingId(s)" @click="move(i, -1, 'up')">Move up</button>
            <button :id="`${id}-${s.id}-down`" type="button" class="btn" :disabled="i === sections.length - 1" :aria-describedby="headingId(s)" @click="move(i, 1, 'down')">Move down</button>
            <button :id="`${id}-${s.id}-remove`" type="button" class="btn btn--quiet btn--danger" :aria-describedby="headingId(s)" @click="remove(i)">Remove</button>
          </div>
        </div>
        <div v-show="open.has(s.id)" :id="panelId(s)" class="sections-item__settings">
          <p v-if="loaded && !typeOf(s.type)" class="alert alert--warning">
            The active theme has no “{{ s.type }}” section, so this one isn’t shown on the page. Remove it or switch back to a theme that has it.
          </p>
          <template v-for="f in typeOf(s.type)?.settings ?? []" :key="f.key">
            <RichTextEditor
              v-if="f.type === 'richtext'"
              :id="inputId(s, f.key)"
              :label="f.label"
              :model-value="valueOf(s, f)"
              @update:model-value="onRich(i, f.key, $event)"
            />
            <div v-else-if="f.type === 'bool'" class="field">
              <label class="check">
                <input :id="inputId(s, f.key)" type="checkbox" :checked="!!valueOf(s, f)" @change="setValue(i, f.key, ($event.target as HTMLInputElement).checked)" />
                {{ f.label }}
              </label>
            </div>
            <div v-else-if="f.type === 'select' || f.type === 'color-token'" class="field">
              <label :for="inputId(s, f.key)">{{ f.label }}</label>
              <select :id="inputId(s, f.key)" :value="valueOf(s, f)" @change="setValue(i, f.key, ($event.target as HTMLSelectElement).value)">
                <option v-for="o in f.type === 'select' ? f.options ?? [] : colors" :key="o" :value="o">{{ o }}</option>
              </select>
            </div>
            <div v-else-if="f.type === 'range' || f.type === 'int'" class="field">
              <label :for="inputId(s, f.key)">{{ f.label }}</label>
              <input
                :id="inputId(s, f.key)"
                type="number"
                step="1"
                :min="f.min ?? undefined"
                :max="f.max ?? undefined"
                :value="valueOf(s, f)"
                @input="onNumber(i, f.key, ($event.target as HTMLInputElement).value)"
              />
            </div>
            <div v-else class="field">
              <label :for="inputId(s, f.key)">{{ f.label }}</label>
              <textarea
                v-if="f.type === 'text' && (f.max ?? 0) > 200"
                :id="inputId(s, f.key)"
                rows="3"
                :maxlength="f.max ?? undefined"
                :value="String(valueOf(s, f) ?? '')"
                @input="setValue(i, f.key, ($event.target as HTMLTextAreaElement).value)"
              ></textarea>
              <input
                v-else
                :id="inputId(s, f.key)"
                type="text"
                :inputmode="f.type === 'url' ? 'url' : undefined"
                :maxlength="f.max ?? undefined"
                :aria-describedby="f.type === 'url' ? inputId(s, f.key) + '-hint' : undefined"
                :value="String(valueOf(s, f) ?? '')"
                @input="setValue(i, f.key, ($event.target as HTMLInputElement).value)"
              />
              <p v-if="f.type === 'url'" :id="inputId(s, f.key) + '-hint'" class="field__hint">A site path like /about, or a full https:// or mailto: address.</p>
            </div>
          </template>
        </div>
      </li>
    </ol>

    <div v-if="types.length" class="sections-add">
      <label :for="`${id}-add`">Add a section</label>
      <div class="toolbar-row" style="margin: 0">
        <select :id="`${id}-add`" v-model="toAdd" :aria-describedby="`${id}-add-desc`">
          <option v-for="t in types" :key="t.type" :value="t.type">{{ t.name }}</option>
        </select>
        <button type="button" class="btn" @click="add">Add section</button>
      </div>
      <p :id="`${id}-add-desc`" class="field__hint">{{ typeOf(toAdd)?.description }}</p>
    </div>
    <p v-if="error" :id="errId" class="field__error">{{ error }}</p>
  </fieldset>
</template>

<style scoped>
.sections-editor {
  border: 1px solid var(--border, #d0d7de);
  border-radius: 6px;
  padding: 0.75rem 1rem 1rem;
  margin: 0 0 1rem;
}
.sections-editor legend {
  font-weight: 600;
  padding: 0 0.25rem;
}
.sections-list {
  list-style: none;
  padding: 0;
  margin: 0 0 1rem;
  display: grid;
  gap: 0.75rem;
}
.sections-item {
  border: 1px solid var(--border, #d0d7de);
  border-radius: 6px;
  padding: 0.75rem;
}
.sections-item__head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
}
.sections-item__title {
  font-size: 1rem;
  margin: 0;
}
.sections-item__actions {
  margin: 0;
}
.sections-item__settings {
  margin-top: 0.75rem;
}
</style>
