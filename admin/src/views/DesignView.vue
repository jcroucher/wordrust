<script setup lang="ts">
// The visual editor (M6, docs/ux/visual-editor.md). It edits only declared
// data (C7): the theme's JSON templates (section lists and settings),
// tokens.json and overrides.json. Every edit autosaves to the server draft
// (database + a `drafts/<user>` commit), never only to the browser; Publish
// turns the draft into one commit and one theme release.
//
// The canvas is the real page rendered with the draft
// (`/_cms/editor/preview/<template>`), same-origin, so the picker listens in
// the frame's document and draws its outline here, in the editor: nothing is
// injected into the page. The Layers tree is the keyboard path to the same
// selection.
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, watch } from 'vue'
import { RouterLink } from 'vue-router'
import { api, ApiError } from '../api'
import { editorApi, previewUrl, type EditorDoc, type Published } from '../design/api'
import LayersTree from '../design/LayersTree.vue'
import SettingsForm from '../design/SettingsForm.vue'
import StylePanel from '../design/StylePanel.vue'
import TokensPanel from '../design/TokensPanel.vue'
import {
  History,
  addSection,
  clearOverrides,
  filesOf,
  moveSection,
  removeSection,
  resolve,
  same,
  setBlockSetting,
  setOverride,
  setSectionSetting,
  setToken,
  stateOf,
  templatesWith,
  type DesignState,
  type Json,
  type Selection,
} from '../design/model'
import { announce } from '../store'
import { useStepUp } from '../stepUp'

// Replaced whole on every change (never mutated), so shallow refs.
const doc = shallowRef<EditorDoc | null>(null)
const loadError = ref('')
const state = shallowRef<DesignState | null>(null)
let history = new History<DesignState | null>(null)
const canUndo = ref(false)
const canRedo = ref(false)
const template = ref('home')
const breakpoint = ref('base')
const selected = ref<string | null>(null)
const tab = ref<'settings' | 'style'>('settings')
const showTokens = ref(false)
const revision = ref(0)
const status = ref('')
const saveError = ref('')
const notice = ref('')
const frame = ref<HTMLIFrameElement | null>(null)
const frameKey = ref(0)
const inspectorHeading = ref<HTMLElement | null>(null)
const outline = reactive({ show: false, top: 0, left: 0, width: 0, height: 0 })
const toAdd = ref('')
const confirmDiscard = ref(false)
const publishing = ref(false)
const publishOpen = ref(false)
const publishError = ref('')
const published = shallowRef<Published | null>(null)
const stepUp = useStepUp()
const askOpen = ref(false)
const askText = ref('')
const asking = ref(false)
const askError = ref('')
const asked = shallowRef<{ id: string; title: string } | null>(null)

const view = computed(() => doc.value?.view ?? null)
const types = computed(() => view.value?.types.sections ?? [])
const blockNames = computed(() => Object.fromEntries((view.value?.types.blocks ?? []).map((b) => [b.type, b.name])))
const colors = computed(() => Object.keys(((view.value?.tokens.color as Record<string, Record<string, string>>) ?? {}).light ?? {}))
const templates = computed(() => Object.keys(state.value?.templates ?? {}).sort((a, b) => order(a) - order(b) || a.localeCompare(b)))
const tpl = computed(() => state.value?.templates[template.value] ?? null)
const files = computed(() => (state.value && view.value ? filesOf(state.value, view.value.live_files) : {}))
const dirty = computed(() => Object.keys(files.value).length > 0)
const draftProblem = computed(() => doc.value?.draft_problem ?? null)
const stale = computed(() => !!doc.value?.draft?.stale)

const FRAME_WIDTHS: Record<string, number> = { base: 375 }
const frameWidth = computed(() => {
  if (breakpoint.value === 'base') return FRAME_WIDTHS.base
  const w = view.value?.breakpoints.find((b) => b.name === breakpoint.value)?.width ?? '1280px'
  const n = parseFloat(w)
  return w.endsWith('rem') || w.endsWith('em') ? n * 16 : n
})
const breakpointOptions = computed(() => [
  { name: 'base', label: `Mobile (375 px)` },
  ...(view.value?.breakpoints ?? []).map((b) => ({ name: b.name, label: `${b.name === 'md' ? 'Tablet' : b.name === 'lg' ? 'Desktop' : b.name} (${b.width} and up)` })),
])

function order(name: string): number {
  return ['home', 'page', 'article', 'archive', 'search', '404'].indexOf(name.split('.')[0]) + 1 || 99
}
function templateLabel(name: string): string {
  const [base, variant] = name.split('.')
  const names: Record<string, string> = { home: 'Home', page: 'Page', article: 'Article', archive: 'Archive', search: 'Search results', '404': 'Not found (404)' }
  const label = names[base] ?? base.charAt(0).toUpperCase() + base.slice(1)
  return variant ? `${label} (${variant})` : label
}

const selection = computed<Selection | null>(() => {
  if (!selected.value || !state.value) return null
  return resolve(state.value, types.value, template.value, selected.value)
})
const selSection = computed(() => (selection.value ? tpl.value?.sections.find((s) => s.id === selection.value!.sectionId) ?? null : null))
const selType = computed(() => types.value.find((t) => t.type === selSection.value?.type) ?? null)
const selBlock = computed(() => (selection.value?.blockId ? selSection.value?.blocks?.find((b) => b.id === selection.value!.blockId) ?? null : null))
const selBlockType = computed(() => view.value?.types.blocks.find((b) => b.type === selBlock.value?.type) ?? null)
const isPart = computed(() => !!selType.value && selType.value.region !== 'main')
const partUses = computed(() => (selSection.value && isPart.value && state.value ? templatesWith(state.value, selSection.value.id, selSection.value.type) : []))
/** A page's own section (styles only: its settings are page content). */
const pageSection = computed(() => !!selected.value?.startsWith('page:'))
const crumbs = computed(() => {
  if (pageSection.value) return ['Page content', selected.value!.split('/').slice(1).join('/')]
  const out: string[] = []
  if (selType.value) out.push(selType.value.name)
  if (selBlock.value) out.push(selBlockType.value?.name ?? selBlock.value.type)
  return out
})
const mainTypes = computed(() => types.value.filter((t) => t.region === 'main'))

// ---- loading -------------------------------------------------------------

async function load() {
  loadError.value = ''
  try {
    doc.value = await editorApi.load()
    const s = stateOf(doc.value.view)
    state.value = s
    history = new History<DesignState | null>(s)
    syncHistory()
    revision.value = doc.value.draft?.revision ?? 0
    status.value = doc.value.draft ? `Draft saved ${time(doc.value.draft.updated_at)}` : 'No changes'
    if (!templates.value.includes(template.value)) template.value = templates.value[0] ?? 'home'
    toAdd.value = mainTypes.value[0]?.type ?? ''
  } catch (e) {
    loadError.value = e instanceof ApiError ? e.message : 'The editor could not be loaded.'
  }
}

function time(iso: string): string {
  return new Date(iso).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
}

function syncHistory() {
  canUndo.value = history.canUndo
  canRedo.value = history.canRedo
}

// ---- editing and saving ---------------------------------------------------

let timer: ReturnType<typeof setTimeout> | undefined
/** The templates the canvas was last rendered with (a change reloads it). */
let rendered: string = ''

function commit(next: DesignState) {
  if (state.value && same(next, state.value)) return
  history.push(next)
  state.value = next
  syncHistory()
  schedule()
}

function schedule() {
  status.value = 'Saving…'
  saveError.value = ''
  clearTimeout(timer)
  timer = setTimeout(() => void save(), 400)
}

let saving: Promise<void> = Promise.resolve()
function save(): Promise<void> {
  saving = saving.then(async () => {
    if (!state.value || !view.value) return
    const live = view.value.live_files
    try {
      const r = await editorApi.save(filesOf(state.value, live), revision.value)
      revision.value = r.draft?.revision ?? 0
      doc.value = { ...doc.value!, view: { ...r.view }, draft: r.draft, draft_problem: null }
      status.value = r.draft ? `Draft saved ${time(r.draft.updated_at)}` : 'No changes'
      announce(r.draft ? 'Draft saved.' : 'No unpublished changes.')
      refreshCanvas(r.view.stylesheet)
    } catch (e) {
      status.value = 'Not saved'
      saveError.value =
        e instanceof ApiError && e.code === 'draft_changed'
          ? 'This draft was changed in another window. Reload the editor to continue.'
          : e instanceof ApiError
            ? (e.fields?.files ?? e.message)
            : 'The draft could not be saved.'
      announce('The draft could not be saved.')
    }
  })
  return saving
}

/** Reloads the canvas when templates changed; otherwise swaps its stylesheet
 * in place (tokens and styles update without a reload). */
function refreshCanvas(stylesheet: string) {
  const templates = JSON.stringify(state.value?.templates ?? {})
  const d = frame.value?.contentDocument
  const link = d?.querySelector<HTMLLinkElement>('link[rel="stylesheet"]')
  if (templates !== rendered || !link) {
    frameKey.value++
    return
  }
  if (link.getAttribute('href') !== stylesheet) {
    link.addEventListener('load', () => place(), { once: true })
    link.setAttribute('href', stylesheet)
  }
}

function undo() {
  if (!history.canUndo) return
  state.value = history.undo()
  syncHistory()
  schedule()
  announce('Undone.')
}

function redo() {
  if (!history.canRedo) return
  state.value = history.redo()
  syncHistory()
  schedule()
  announce('Redone.')
}

function onKeydown(e: KeyboardEvent) {
  const t = e.target as HTMLElement | null
  if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)) return
  if (!(e.metaKey || e.ctrlKey) || e.key.toLowerCase() !== 'z') return
  e.preventDefault()
  if (e.shiftKey) redo()
  else undo()
}

function changeSetting(key: string, value: Json | undefined) {
  if (!state.value || !selection.value) return
  const sel = selection.value
  commit(
    sel.blockId
      ? setBlockSetting(state.value, types.value, template.value, sel.sectionId, sel.blockId, key, value)
      : setSectionSetting(state.value, types.value, template.value, sel.sectionId, key, value),
  )
}

function changeStyle(property: string, value: string | null) {
  if (!state.value || !selected.value) return
  commit(setOverride(state.value, selected.value, breakpoint.value, property, value))
}

function changeToken(path: string[], value: string) {
  if (state.value) commit(setToken(state.value, path, value))
}

function move(delta: -1 | 1) {
  if (!state.value || !selection.value) return
  commit(moveSection(state.value, types.value, template.value, selection.value.sectionId, delta))
  announce(delta < 0 ? 'Moved up.' : 'Moved down.')
}

function remove() {
  if (!state.value || !selection.value) return
  commit(removeSection(state.value, types.value, template.value, selection.value.sectionId))
  selected.value = null
  announce('Section removed.')
}

function add() {
  if (!state.value || !toAdd.value) return
  const after = selection.value && !isPart.value ? selection.value.sectionId : undefined
  const r = addSection(state.value, types.value, template.value, toAdd.value, after)
  commit(r.state)
  const type = types.value.find((t) => t.type === toAdd.value)
  if (type) void select(`${template.value}/${r.id}`)
  announce(`${type?.name ?? 'Section'} added.`)
}

function deleteOrphan(id: string) {
  if (state.value) commit(clearOverrides(state.value, id))
}

async function discard() {
  if (!confirmDiscard.value) {
    confirmDiscard.value = true
    return
  }
  confirmDiscard.value = false
  clearTimeout(timer)
  await saving
  try {
    await editorApi.discard()
    selected.value = null
    await load()
    frameKey.value++
    announce('Draft discarded.')
  } catch (e) {
    saveError.value = e instanceof ApiError ? e.message : 'The draft could not be discarded.'
  }
}

async function publish() {
  publishError.value = ''
  publishing.value = true
  clearTimeout(timer)
  try {
    await save()
    await stepUp.ensure()
    published.value = await editorApi.publish(revision.value)
    publishOpen.value = false
    announce(`Published. Release ${published.value.release_id.slice(0, 8)} is live.`)
    await load()
    frameKey.value++
  } catch (e) {
    publishError.value = stepUp.message(e, 'The draft could not be published.')
  } finally {
    publishing.value = false
  }
}

const summary = computed(() => {
  const out: string[] = []
  for (const path of Object.keys(files.value).sort()) {
    if (path === 'tokens.json') out.push('Design tokens')
    else if (path === 'overrides.json') out.push('Element styles')
    else out.push(`${templateLabel(path.replace(/^templates\//, '').replace(/\.json$/, ''))} template`)
  }
  return out
})

/** "Ask AI about this": a change request scoped to the selection (E16a-11). */
async function ask() {
  if (!selected.value || !askText.value.trim()) return
  asking.value = true
  askError.value = ''
  try {
    const cr = await api.askAboutElement(askText.value.trim(), template.value, selected.value)
    asked.value = { id: cr.id, title: cr.title }
    askText.value = ''
    askOpen.value = false
    announce('Asked the AI. The change request is open.')
  } catch (e) {
    askError.value = e instanceof ApiError ? (e.fields?.scope ?? e.fields?.message ?? e.message) : 'The AI could not be asked.'
  } finally {
    asking.value = false
  }
}

// ---- canvas and picker ----------------------------------------------------

const src = computed(() => previewUrl(template.value, frameKey.value))

function onFrameLoad() {
  const f = frame.value
  const d = f?.contentDocument
  if (!d) return
  rendered = JSON.stringify(state.value?.templates ?? {})
  d.addEventListener(
    'click',
    (e) => {
      e.preventDefault()
      e.stopPropagation()
      const el = (e.target as Element | null)?.closest?.('[data-cms-id]')
      const id = el?.getAttribute('data-cms-id')
      if (!id) {
        notice.value = 'This part of the template isn’t editable visually. Ask AI to make it a setting.'
        return
      }
      notice.value = ''
      void select(id)
    },
    true,
  )
  d.addEventListener('submit', (e) => e.preventDefault(), true)
  f.contentWindow?.addEventListener('scroll', place, { passive: true })
  f.contentWindow?.addEventListener('resize', place)
  place()
}

/** Positions the selection outline over the selected element. */
function place() {
  const f = frame.value
  const d = f?.contentDocument
  const el = selected.value ? d?.querySelector(`[data-cms-id="${CSS.escape(selected.value)}"]`) : null
  if (!f || !el) {
    outline.show = false
    return
  }
  const r = el.getBoundingClientRect()
  outline.show = true
  outline.top = f.offsetTop + Math.max(0, r.top)
  outline.left = f.offsetLeft + Math.max(0, r.left)
  outline.width = Math.min(r.width, f.clientWidth)
  outline.height = Math.max(0, Math.min(r.bottom, f.clientHeight) - Math.max(0, r.top))
}

async function select(id: string) {
  selected.value = id
  if (pageSection.value) tab.value = 'style'
  await nextTick()
  const el = frame.value?.contentDocument?.querySelector(`[data-cms-id="${CSS.escape(id)}"]`)
  el?.scrollIntoView({ block: 'nearest' })
  place()
  inspectorHeading.value?.focus()
}

function backToTree() {
  const id = selected.value
  if (id) document.querySelector<HTMLElement>(`[data-layer="${CSS.escape(id)}"]`)?.focus()
}

watch(template, () => {
  selected.value = null
  notice.value = ''
})
watch([breakpoint, frameWidth], async () => {
  await nextTick()
  place()
})

onMounted(() => {
  void load()
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('resize', place)
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('resize', place)
  clearTimeout(timer)
})
</script>

<template>
  <div class="page-head">
    <h1>Design</h1>
  </div>
  <div v-if="loadError" class="alert alert--error" role="alert">{{ loadError }}</div>

  <div v-if="view && state && tpl" class="design">
    <div class="design__toolbar" role="toolbar" aria-label="Editor">
      <div class="field design__template">
        <label for="design-template">Template</label>
        <select id="design-template" v-model="template">
          <option v-for="t in templates" :key="t" :value="t">{{ templateLabel(t) }}</option>
        </select>
      </div>
      <fieldset class="design__breakpoints">
        <legend>Width</legend>
        <label v-for="b in breakpointOptions" :key="b.name" class="design__bp">
          <input v-model="breakpoint" type="radio" name="design-breakpoint" :value="b.name" />
          {{ b.label }}
        </label>
      </fieldset>
      <div class="design__history">
        <button type="button" class="btn" :disabled="!canUndo" aria-keyshortcuts="Control+Z Meta+Z" @click="undo">Undo</button>
        <button type="button" class="btn" :disabled="!canRedo" aria-keyshortcuts="Control+Shift+Z Meta+Shift+Z" @click="redo">Redo</button>
      </div>
      <p class="design__status muted">{{ status }}</p>
      <div class="design__actions">
        <button type="button" class="btn" :disabled="!dirty && !doc?.draft" @click="discard">
          {{ confirmDiscard ? 'Discard all changes?' : 'Discard' }}
        </button>
        <button v-if="confirmDiscard" type="button" class="btn btn--quiet" @click="confirmDiscard = false">Keep editing</button>
        <button type="button" class="btn btn--primary" :disabled="!dirty || !!draftProblem" @click="publishOpen = !publishOpen">Publish…</button>
      </div>
    </div>

    <div v-if="saveError" class="alert alert--error" role="alert">{{ saveError }}</div>
    <div v-if="draftProblem" class="alert alert--error" role="alert">
      Your draft no longer fits the live theme: {{ draftProblem }} Discard it to keep editing.
    </div>
    <div v-else-if="stale" class="alert alert--warning" role="status">
      The live site changed after this draft started. Publishing replaces the changed files with your draft; check the
      canvas first, or discard the draft.
    </div>
    <p v-if="published" class="alert alert--success" role="status">
      Published as release <code>{{ published.release_id.slice(0, 8) }}</code>.
      <RouterLink to="/releases">See it in Releases</RouterLink>.
    </p>

    <section v-if="publishOpen" class="card design__publish" aria-labelledby="publish-h">
      <h2 id="publish-h">Publish these changes</h2>
      <p>One commit and one theme release, live at once. Roll back from Releases if you need to.</p>
      <ul>
        <li v-for="line in summary" :key="line">{{ line }}</li>
      </ul>
      <div v-if="stepUp.needsPassword.value" class="field">
        <label for="design-password">Your password</label>
        <input id="design-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" aria-describedby="design-password-hint" />
        <p id="design-password-hint" class="field__hint">Releasing a change needs your password again.</p>
      </div>
      <p v-if="publishError" class="field__error" role="alert">{{ publishError }}</p>
      <div class="design__actions">
        <button type="button" class="btn btn--primary" :disabled="publishing" @click="publish">{{ publishing ? 'Publishing…' : 'Publish' }}</button>
        <button type="button" class="btn btn--quiet" @click="publishOpen = false">Cancel</button>
      </div>
    </section>

    <div class="design__body">
      <aside class="design__layers" aria-labelledby="layers-h">
        <h2 id="layers-h" class="design__h">Layers</h2>
        <LayersTree :template="template" :tpl="tpl" :types="types" :block-names="blockNames" :selected="selected" @select="select" />
        <div class="field design__add">
          <label for="design-add">Add a section</label>
          <select id="design-add" v-model="toAdd">
            <option v-for="t in mainTypes" :key="t.type" :value="t.type">{{ t.name }}</option>
          </select>
          <button type="button" class="btn" :disabled="!toAdd" @click="add">Add section</button>
        </div>
        <div v-if="view.orphans.length" class="design__orphans">
          <h3 class="design__h">Orphaned styles</h3>
          <p class="field__hint">Styles for elements no template has any more. They're kept so undo works.</p>
          <ul>
            <li v-for="id in view.orphans" :key="id">
              <code>{{ id }}</code>
              <button type="button" class="btn btn--quiet btn--small" @click="deleteOrphan(id)">Delete styles for {{ id }}</button>
            </li>
          </ul>
        </div>
        <button type="button" class="btn design__tokens-toggle" :aria-expanded="showTokens" aria-controls="design-tokens" @click="showTokens = !showTokens">
          Tokens {{ showTokens ? '▾' : '▸' }}
        </button>
      </aside>

      <div class="design__canvas">
        <p v-if="notice" class="alert alert--info" role="status">{{ notice }}</p>
        <!-- Scrolls when the frame is wider than the panel: focusable so the keyboard can scroll it. -->
        <div class="design__frame-wrap" tabindex="0" role="region" aria-label="Canvas">
          <iframe
            :key="frameKey"
            ref="frame"
            class="design__frame"
            :src="src"
            :style="{ width: `${frameWidth}px` }"
            :title="`Preview of the ${templateLabel(template)} template at ${frameWidth} pixels`"
            @load="onFrameLoad"
          ></iframe>
          <div
            v-show="outline.show"
            class="design__outline"
            aria-hidden="true"
            :style="{ top: `${outline.top}px`, left: `${outline.left}px`, width: `${outline.width}px`, height: `${outline.height}px` }"
          >
            <span class="design__chip">{{ crumbs.join(' › ') }}</span>
          </div>
        </div>
      </div>

      <aside class="design__inspector" aria-labelledby="inspector-h" @keydown.esc="backToTree">
        <h2 id="inspector-h" ref="inspectorHeading" class="design__h" tabindex="-1">
          {{ crumbs.length ? crumbs.join(' › ') : 'Nothing selected' }}
        </h2>
        <template v-if="showTokens">
          <div id="design-tokens">
            <TokensPanel :state="state" :types="types" @set="changeToken" />
          </div>
        </template>
        <p v-else-if="!selected" class="muted">Choose an element in the canvas or in Layers.</p>
        <template v-else>
          <p v-if="isPart" class="alert alert--info">Part: used on {{ partUses.length }} template(s). Settings change everywhere it's used.</p>
          <div class="design__tabs" role="tablist" aria-label="Inspector">
            <button
              id="tab-settings"
              type="button"
              role="tab"
              :aria-selected="tab === 'settings'"
              aria-controls="panel-settings"
              :tabindex="tab === 'settings' ? 0 : -1"
              :disabled="pageSection"
              @click="tab = 'settings'"
              @keydown.right.prevent="tab = 'style'"
            >Settings</button>
            <button
              id="tab-style"
              type="button"
              role="tab"
              :aria-selected="tab === 'style'"
              aria-controls="panel-style"
              :tabindex="tab === 'style' ? 0 : -1"
              @click="tab = 'style'"
              @keydown.left.prevent="tab = pageSection ? 'style' : 'settings'"
            >Style</button>
          </div>
          <div v-if="tab === 'settings'" id="panel-settings" role="tabpanel" aria-labelledby="tab-settings">
            <p v-if="pageSection" class="muted">This section is part of the page's content: change its settings in the page editor.</p>
            <SettingsForm
              v-else-if="selBlock"
              :defs="selBlockType?.settings ?? []"
              :values="selBlock.settings"
              :colors="colors"
              id-prefix="setting"
              @change="changeSetting"
            />
            <SettingsForm v-else :defs="selType?.settings ?? []" :values="selSection?.settings" :colors="colors" id-prefix="setting" @change="changeSetting" />
            <div v-if="selSection && !selBlock && !isPart" class="design__actions">
              <button type="button" class="btn" @click="move(-1)">Move up</button>
              <button type="button" class="btn" @click="move(1)">Move down</button>
              <button type="button" class="btn btn--danger" @click="remove">Remove section</button>
            </div>
          </div>
          <div v-if="tab === 'style'" id="panel-style" role="tabpanel" aria-labelledby="tab-style">
            <StylePanel
              :cms-id="selected"
              :breakpoint="breakpoint"
              :breakpoints="view.breakpoints"
              :overrides="state.overrides.overrides"
              :properties="view.properties"
              :token-names="view.token_names"
              @set="changeStyle"
            />
          </div>
          <div v-if="!pageSection" class="design__ask">
            <button type="button" class="btn" :aria-expanded="askOpen" aria-controls="design-ask" @click="askOpen = !askOpen">Ask AI about this</button>
            <form v-if="askOpen" id="design-ask" class="stack" @submit.prevent="ask">
              <div class="field">
                <label for="design-ask-text">What should change?</label>
                <textarea id="design-ask-text" v-model="askText" rows="3" aria-describedby="design-ask-hint"></textarea>
                <p id="design-ask-hint" class="field__hint">The AI may change only this element's files; you review and approve its change.</p>
              </div>
              <p v-if="askError" class="field__error" role="alert">{{ askError }}</p>
              <button type="submit" class="btn btn--primary" :disabled="asking || !askText.trim()">{{ asking ? 'Asking…' : 'Ask' }}</button>
            </form>
            <p v-if="asked" class="alert alert--success" role="status">
              Asked. <RouterLink :to="`/changes/${asked.id}`">{{ asked.title }}</RouterLink>
            </p>
          </div>
        </template>
      </aside>
    </div>
  </div>
</template>

<style scoped>
.design {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}
.design__toolbar {
  display: flex;
  flex-wrap: wrap;
  gap: 0.75rem 1.25rem;
  align-items: flex-end;
}
.design__breakpoints {
  border: 0;
  margin: 0;
  padding: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 0.25rem 0.75rem;
}
.design__breakpoints legend {
  font-weight: 600;
  margin-bottom: 0.25rem;
}
.design__bp {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  min-height: 24px;
}
.design__history,
.design__actions {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
}
.design__status {
  margin: 0;
  min-width: 9rem;
}
.design__body {
  display: grid;
  grid-template-columns: minmax(12rem, 16rem) minmax(0, 1fr) minmax(16rem, 22rem);
  gap: 1rem;
  align-items: start;
}
@media (max-width: 1100px) {
  .design__body {
    grid-template-columns: 1fr;
  }
}
.design__h {
  font-size: 1rem;
  margin: 0 0 0.5rem;
}
.design__canvas {
  min-width: 0;
}
.design__frame-wrap {
  position: relative;
  overflow: auto;
  border: 1px solid var(--border, #d0d7de);
  border-radius: 6px;
  background: var(--surface, #f6f8fa);
  height: 75vh;
}
.design__frame-wrap:focus-visible {
  outline: 3px solid #0b5cad;
  outline-offset: 2px;
}
.design__frame {
  display: block;
  height: 100%;
  border: 0;
  background: #fff;
  margin: 0 auto;
}
.design__outline {
  position: absolute;
  pointer-events: none;
  outline: 3px solid #0b5cad;
  outline-offset: -1px;
  box-shadow: 0 0 0 1px #fff;
}
.design__chip {
  position: absolute;
  top: 0;
  left: 0;
  transform: translateY(-100%);
  background: #0b5cad;
  color: #fff;
  font-size: 0.75rem;
  padding: 0.1rem 0.4rem;
  white-space: nowrap;
}
.design__tabs {
  display: flex;
  gap: 0.25rem;
  margin-bottom: 0.75rem;
}
.design__tabs [role='tab'] {
  min-height: 2rem;
  padding: 0.25rem 0.75rem;
  border: 1px solid var(--border, #d0d7de);
  background: transparent;
  border-radius: 4px 4px 0 0;
}
.design__tabs [role='tab'][aria-selected='true'] {
  font-weight: 600;
  border-bottom: 3px solid currentColor;
}
.design__add,
.design__orphans,
.design__tokens-toggle {
  margin-top: 1rem;
}
.design__orphans ul {
  padding-left: 1rem;
}
.design__ask {
  margin-top: 1rem;
}
.design__publish h2 {
  margin-top: 0;
}
</style>
