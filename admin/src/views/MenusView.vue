<script setup lang="ts">
// Menus (E04-09): build nested menus of pages, posts, categories, tags and
// custom links, and assign them to the theme's menu locations. Reordering and
// nesting use buttons (no drag and drop), so it all works from the keyboard.
import { computed, onMounted, ref } from 'vue'
import { api, ApiError, type Menu, type MenuItem, type MenuItemKind, type MenuLocation, type ObjectSummary, type Term } from '../api'
import { announce } from '../store'

/** Deepest nesting the server accepts (top level is 0 here). */
const MAX_DEPTH = 2

interface Row {
  key: number
  item: Omit<MenuItem, 'children'>
  depth: number
}

const menus = ref<Menu[]>([])
const locations = ref<MenuLocation[]>([])
const selectedId = ref('')
const name = ref('')
const rows = ref<Row[]>([])
const error = ref('')
const saved = ref('')
const conflict = ref(false)
const saving = ref(false)
const dirty = ref(false)
const newMenuName = ref('')
let nextKey = 1

// Things to link to.
const pages = ref<ObjectSummary[]>([])
const posts = ref<ObjectSummary[]>([])
const categories = ref<Term[]>([])
const tags = ref<Term[]>([])

const selected = computed(() => menus.value.find((m) => m.id === selectedId.value) ?? null)

async function load() {
  error.value = ''
  try {
    const [m, l] = await Promise.all([api.menus(), api.menuLocations()])
    menus.value = m
    locations.value = l
    if (!selected.value && m.length) select(m[0]!.id)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load menus.'
  }
}

onMounted(() => {
  load()
  api.listObjects('core.page', { status: 'published', limit: 100 }).then((p) => (pages.value = p.items), () => undefined)
  api.listObjects('core.article', { status: 'published', limit: 100 }).then((p) => (posts.value = p.items), () => undefined)
  api.terms('core.category').then((t) => (categories.value = t), () => undefined)
  api.terms('core.tag').then((t) => (tags.value = t), () => undefined)
})

function flatten(items: MenuItem[], depth = 0, out: Row[] = []): Row[] {
  for (const { children, ...item } of items) {
    out.push({ key: nextKey++, item: { ...item }, depth })
    flatten(children ?? [], depth + 1, out)
  }
  return out
}

/** Rebuilds the tree from rows; depths were kept valid by `normalize`. */
function tree(): MenuItem[] {
  const root: MenuItem[] = []
  const stack: MenuItem[][] = [root]
  for (const r of rows.value) {
    const node: MenuItem = { ...r.item, children: [] }
    stack.length = r.depth + 1
    stack[r.depth]!.push(node)
    stack[r.depth + 1] = node.children
  }
  return root
}

/** Each row nests at most one level deeper than the row above it. */
function normalize() {
  let prev = -1
  for (const r of rows.value) {
    r.depth = Math.max(0, Math.min(r.depth, prev + 1, MAX_DEPTH))
    prev = r.depth
  }
}

function select(id: string) {
  if (dirty.value && !window.confirm('You have unsaved changes to this menu. Switch and lose them?')) return
  const m = menus.value.find((x) => x.id === id)
  selectedId.value = id
  name.value = m?.name ?? ''
  rows.value = flatten(m?.items ?? [])
  dirty.value = false
  saved.value = ''
  conflict.value = false
}

function changed() {
  dirty.value = true
  saved.value = ''
}

function move(i: number, by: -1 | 1) {
  const j = i + by
  if (j < 0 || j >= rows.value.length) return
  const list = rows.value
  ;[list[i], list[j]] = [list[j]!, list[i]!]
  normalize()
  changed()
  announce(`Moved ${describe(list[j]!)} ${by < 0 ? 'up' : 'down'}.`)
}
function indent(i: number, by: -1 | 1) {
  rows.value[i]!.depth += by
  normalize()
  changed()
  announce(`${describe(rows.value[i]!)} is now at level ${rows.value[i]!.depth + 1}.`)
}
function remove(i: number) {
  const [r] = rows.value.splice(i, 1)
  normalize()
  changed()
  if (r) announce(`Removed ${describe(r)}.`)
}

// Adding items.
type AddKind = 'page' | 'post' | 'category' | 'tag' | 'url'
const addKind = ref<AddKind>('page')
const addTarget = ref('')
const addLabel = ref('')
const addUrl = ref('')
const addError = ref('')
const targetOptions = computed<{ id: string; title: string }[]>(() => {
  switch (addKind.value) {
    case 'page':
      return pages.value.map((p) => ({ id: p.id, title: p.title || '(no title)' }))
    case 'post':
      return posts.value.map((p) => ({ id: p.id, title: p.title || '(no title)' }))
    case 'category':
      return categories.value.map((t) => ({ id: t.id, title: t.name }))
    case 'tag':
      return tags.value.map((t) => ({ id: t.id, title: t.name }))
    default:
      return []
  }
})

function addItem() {
  addError.value = ''
  const kind: MenuItemKind = addKind.value === 'url' ? 'url' : addKind.value === 'page' || addKind.value === 'post' ? 'object' : 'term'
  const item: Omit<MenuItem, 'children'> = { kind, label: addLabel.value.trim() }
  if (kind === 'url') {
    if (!item.label || !addUrl.value.trim()) {
      addError.value = 'A custom link needs a label and a URL.'
      return
    }
    item.url = addUrl.value.trim()
  } else {
    if (!addTarget.value) {
      addError.value = 'Choose what to link to.'
      return
    }
    item.target = addTarget.value
    if (kind === 'object') item.type = addKind.value === 'page' ? 'core.page' : 'core.article'
    else item.taxonomy = addKind.value === 'category' ? 'core.category' : 'core.tag'
  }
  rows.value.push({ key: nextKey++, item, depth: 0 })
  changed()
  announce(`Added ${describe(rows.value.at(-1)!)}.`)
  addTarget.value = ''
  addLabel.value = ''
  addUrl.value = ''
}

/** What a row links to, for people: its label or its target's name. */
function targetName(r: Row): string {
  const i = r.item
  if (i.kind === 'url') return i.url ?? ''
  const pool: { id: string; title?: string; name?: string }[] =
    i.type === 'core.page' ? pages.value : i.type === 'core.article' ? posts.value : i.taxonomy === 'core.tag' ? tags.value : categories.value
  const hit = pool.find((x) => x.id === i.target)
  return hit ? (hit.title ?? hit.name ?? '') : '(not published or deleted: hidden on the site)'
}
function kindName(r: Row): string {
  const i = r.item
  if (i.kind === 'url') return 'Custom link'
  if (i.kind === 'term') return i.taxonomy === 'core.tag' ? 'Tag' : 'Category'
  return i.type === 'core.page' ? 'Page' : i.type === 'core.article' ? 'Post' : (i.type ?? 'Item')
}
function describe(r: Row): string {
  return r.item.label || targetName(r) || kindName(r)
}

async function createMenu() {
  const n = newMenuName.value.trim()
  if (!n) return
  error.value = ''
  try {
    const m = await api.createMenu(n)
    menus.value = [...menus.value, m]
    newMenuName.value = ''
    dirty.value = false
    select(m.id)
    announce(`Created the menu ${m.name}.`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not create the menu.'
  }
}

async function save() {
  const m = selected.value
  if (!m) return
  saving.value = true
  error.value = ''
  conflict.value = false
  try {
    const updated = await api.updateMenu(m.id, m.version, { name: name.value, items: tree() })
    menus.value = menus.value.map((x) => (x.id === updated.id ? updated : x))
    dirty.value = false
    saved.value = 'Menu saved.'
    announce('Menu saved.')
  } catch (e) {
    if (e instanceof ApiError && e.isConflict) conflict.value = true
    else error.value = e instanceof ApiError ? e.message : 'Could not save the menu.'
    announce('Menu not saved.')
  } finally {
    saving.value = false
  }
}

async function deleteMenu() {
  const m = selected.value
  if (!m || !window.confirm(`Delete the menu “${m.name}”? Locations using it fall back to the theme's default.`)) return
  try {
    await api.deleteMenu(m.id)
    menus.value = menus.value.filter((x) => x.id !== m.id)
    locations.value = locations.value.map((l) => (l.menu_id === m.id ? { ...l, menu_id: null } : l))
    dirty.value = false
    selectedId.value = ''
    rows.value = []
    if (menus.value.length) select(menus.value[0]!.id)
    announce(`Deleted the menu ${m.name}.`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not delete the menu.'
  }
}

async function assign(loc: MenuLocation, menuId: string) {
  try {
    await api.assignMenu(loc.location, menuId || null)
    loc.menu_id = menuId || null
    announce(menuId ? `${loc.label} now shows ${menus.value.find((m) => m.id === menuId)?.name}.` : `${loc.label} uses the theme default.`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not assign the menu.'
  }
}

async function reload() {
  dirty.value = false
  selectedId.value = ''
  await load()
}
</script>

<template>
  <div class="page-head">
    <h1>Menus</h1>
  </div>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
  <div v-if="conflict" class="alert alert--error" role="alert">
    <strong>Not saved: someone else changed this menu.</strong>
    <div style="margin-top: 0.5rem"><button type="button" class="btn" @click="reload">Reload menus</button></div>
  </div>
  <p v-if="saved && !error" class="alert alert--success">{{ saved }}</p>

  <div class="grid-2">
    <div class="stack">
      <div class="toolbar-row">
        <div v-if="menus.length">
          <label for="menu-select">Menu</label>
          <select id="menu-select" :value="selectedId" @change="select(($event.target as HTMLSelectElement).value)">
            <option v-for="m in menus" :key="m.id" :value="m.id">{{ m.name }}</option>
          </select>
        </div>
        <form class="toolbar-row" style="margin: 0" @submit.prevent="createMenu">
          <div>
            <label for="menu-new">New menu name</label>
            <input id="menu-new" v-model="newMenuName" type="text" />
          </div>
          <button type="submit" class="btn">Create menu</button>
        </form>
      </div>

      <form v-if="selected" class="card stack" novalidate @submit.prevent="save">
        <div class="field">
          <label for="menu-name">Menu name</label>
          <input id="menu-name" v-model="name" type="text" @input="changed" />
        </div>

        <h2 style="margin: 0; font-size: 1.05rem">Items</h2>
        <p v-if="!rows.length" class="muted">This menu is empty. Add items below.</p>
        <ul class="menu-rows">
          <li v-for="(r, i) in rows" :key="r.key" :style="{ marginLeft: `${r.depth * 1.5}rem` }">
            <div class="menu-row">
              <div class="menu-row__main">
                <span class="muted">{{ kindName(r) }}<span v-if="r.depth" class="visually-hidden">, level {{ r.depth + 1 }}</span>:</span>
                {{ targetName(r) }}
                <div class="field" style="margin: 0.25rem 0 0">
                  <label :for="`item-label-${r.key}`">Label<span class="visually-hidden"> for {{ targetName(r) }}</span></label>
                  <input :id="`item-label-${r.key}`" v-model="r.item.label" type="text" :placeholder="r.item.kind === 'url' ? '' : 'Defaults to the title'" @input="changed" />
                </div>
              </div>
              <div class="toolbar-row menu-row__actions">
                <button type="button" class="btn btn--quiet" :disabled="i === 0" @click="move(i, -1)">Up<span class="visually-hidden">: move {{ describe(r) }} up</span></button>
                <button type="button" class="btn btn--quiet" :disabled="i === rows.length - 1" @click="move(i, 1)">Down<span class="visually-hidden">: move {{ describe(r) }} down</span></button>
                <button type="button" class="btn btn--quiet" :disabled="i === 0 || r.depth >= MAX_DEPTH || r.depth > rows[i - 1]!.depth" @click="indent(i, 1)">Indent<span class="visually-hidden"> {{ describe(r) }}</span></button>
                <button type="button" class="btn btn--quiet" :disabled="r.depth === 0" @click="indent(i, -1)">Outdent<span class="visually-hidden"> {{ describe(r) }}</span></button>
                <button type="button" class="btn btn--quiet btn--danger" @click="remove(i)">Remove<span class="visually-hidden"> {{ describe(r) }}</span></button>
              </div>
            </div>
          </li>
        </ul>

        <div class="toolbar-row" style="margin: 0">
          <button type="submit" class="btn btn--primary" :disabled="saving">{{ saving ? 'Saving…' : 'Save menu' }}</button>
          <button type="button" class="btn btn--quiet btn--danger" @click="deleteMenu">Delete menu</button>
        </div>
      </form>

      <fieldset v-if="selected" class="card stack">
        <legend>Add an item</legend>
        <div class="field">
          <label for="add-kind">Link to</label>
          <select id="add-kind" v-model="addKind" @change="addTarget = ''">
            <option value="page">Page</option>
            <option value="post">Post</option>
            <option value="category">Category</option>
            <option value="tag">Tag</option>
            <option value="url">Custom link</option>
          </select>
        </div>
        <div v-if="addKind !== 'url'" class="field">
          <label for="add-target">Item</label>
          <select id="add-target" v-model="addTarget">
            <option value="">Choose…</option>
            <option v-for="o in targetOptions" :key="o.id" :value="o.id">{{ o.title }}</option>
          </select>
        </div>
        <div v-else class="field">
          <label for="add-url">URL</label>
          <input id="add-url" v-model="addUrl" type="text" inputmode="url" aria-describedby="add-url-hint" />
          <p id="add-url-hint" class="field__hint">A path on this site (/about) or a full address (https://…).</p>
        </div>
        <div class="field">
          <label for="add-label">Label{{ addKind === 'url' ? '' : ' (optional)' }}</label>
          <input id="add-label" v-model="addLabel" type="text" />
        </div>
        <p v-if="addError" class="field__error" role="alert">{{ addError }}</p>
        <div><button type="button" class="btn" @click="addItem">Add to menu</button></div>
      </fieldset>
    </div>

    <aside class="card stack" aria-labelledby="locations-title">
      <h2 id="locations-title" style="margin: 0; font-size: 1.05rem">Theme locations</h2>
      <p v-if="!locations.length" class="muted">The active theme declares no menu locations.</p>
      <div v-for="loc in locations" :key="loc.location" class="field">
        <label :for="`loc-${loc.location}`">{{ loc.label }}</label>
        <select :id="`loc-${loc.location}`" :value="loc.menu_id ?? ''" @change="assign(loc, ($event.target as HTMLSelectElement).value)">
          <option value="">(theme default)</option>
          <option v-for="m in menus" :key="m.id" :value="m.id">{{ m.name }}</option>
        </select>
      </div>
    </aside>
  </div>
</template>

<style scoped>
.menu-rows {
  list-style: none;
  margin: 0;
  padding: 0;
}
.menu-row {
  border: 1px solid var(--border);
  border-radius: var(--radius);
  padding: 0.5rem;
  margin-bottom: 0.5rem;
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
  justify-content: space-between;
}
.menu-row__main {
  flex: 1 1 14rem;
  min-width: 0;
  overflow-wrap: anywhere;
}
.menu-row__actions {
  margin: 0;
  align-items: flex-start;
}
</style>
