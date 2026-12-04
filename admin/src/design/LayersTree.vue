<script setup lang="ts">
// The Layers panel (E16a-05): the current template's sections and their
// blocks as an ARIA tree. Arrow keys move, Right/Left open and close a
// section, Home/End jump, Enter or Space selects. Selecting here is the
// keyboard path to everything the canvas picker does (WCAG 2.1.1).
import { computed, nextTick, ref, watch } from 'vue'
import { sectionCmsId, type SectionTypeDef, type TemplateJson } from './model'

const props = defineProps<{
  template: string
  tpl: TemplateJson
  types: SectionTypeDef[]
  blockNames: Record<string, string>
  selected: string | null
}>()
const emit = defineEmits<{ select: [cmsId: string] }>()

interface Item {
  cmsId: string
  label: string
  level: 1 | 2
  part: boolean
  parent?: string
  hasChildren: boolean
}

const expanded = ref<Set<string>>(new Set())
const focused = ref<string | null>(null)
const root = ref<HTMLElement | null>(null)

function heading(settings: Record<string, unknown> | undefined): string {
  for (const key of ['heading', 'label', 'title']) {
    const v = settings?.[key]
    if (typeof v === 'string' && v.trim()) return v.trim()
  }
  return ''
}

const all = computed<Item[]>(() => {
  const out: Item[] = []
  for (const s of props.tpl.sections) {
    const def = props.types.find((t) => t.type === s.type)
    const region = def?.region ?? 'main'
    const id = sectionCmsId(props.template, region, s.id)
    const h = heading(s.settings)
    out.push({
      cmsId: id,
      label: `${def?.name ?? s.type}${h ? `: ${h}` : ''}`,
      level: 1,
      part: region !== 'main',
      hasChildren: !!s.blocks?.length,
    })
    for (const b of s.blocks ?? []) {
      const bh = heading(b.settings)
      out.push({
        cmsId: `${id}/${b.id}`,
        label: `${props.blockNames[b.type] ?? b.type}${bh ? `: ${bh}` : ''}`,
        level: 2,
        part: false,
        parent: id,
        hasChildren: false,
      })
    }
  }
  return out
})

/** Items whose parent is open. */
const visible = computed(() => all.value.filter((i) => !i.parent || expanded.value.has(i.parent)))

// Selecting a block in the canvas opens its section.
watch(
  () => props.selected,
  (id) => {
    const item = all.value.find((i) => i.cmsId === id)
    if (item?.parent) expanded.value = new Set([...expanded.value, item.parent])
    if (id) focused.value = id
  },
  { immediate: true },
)

const tabStop = computed(() => {
  const ids = visible.value.map((i) => i.cmsId)
  if (focused.value && ids.includes(focused.value)) return focused.value
  if (props.selected && ids.includes(props.selected)) return props.selected
  return ids[0] ?? null
})

async function focusItem(id: string) {
  focused.value = id
  await nextTick()
  root.value?.querySelector<HTMLElement>(`[data-layer="${CSS.escape(id)}"]`)?.focus()
}

function toggle(item: Item, open?: boolean) {
  const next = new Set(expanded.value)
  const want = open ?? !next.has(item.cmsId)
  if (want) next.add(item.cmsId)
  else next.delete(item.cmsId)
  expanded.value = next
}

function onKey(e: KeyboardEvent, item: Item) {
  const list = visible.value
  const at = list.findIndex((i) => i.cmsId === item.cmsId)
  const go = (i: number) => {
    const target = list[Math.max(0, Math.min(list.length - 1, i))]
    if (target) void focusItem(target.cmsId)
  }
  switch (e.key) {
    case 'ArrowDown':
      go(at + 1)
      break
    case 'ArrowUp':
      go(at - 1)
      break
    case 'Home':
      go(0)
      break
    case 'End':
      go(list.length - 1)
      break
    case 'ArrowRight':
      if (item.hasChildren && !expanded.value.has(item.cmsId)) toggle(item, true)
      else if (item.hasChildren) go(at + 1)
      else return
      break
    case 'ArrowLeft':
      if (item.hasChildren && expanded.value.has(item.cmsId)) toggle(item, false)
      else if (item.parent) void focusItem(item.parent)
      else return
      break
    case 'Enter':
    case ' ':
      emit('select', item.cmsId)
      break
    default:
      return
  }
  e.preventDefault()
}
</script>

<template>
  <ul ref="root" class="layers" role="tree" aria-label="Layers">
    <template v-for="item in visible" :key="item.cmsId">
      <li
        role="treeitem"
        :data-layer="item.cmsId"
        :aria-level="item.level"
        :aria-selected="item.cmsId === selected"
        :aria-expanded="item.hasChildren ? expanded.has(item.cmsId) : undefined"
        :tabindex="item.cmsId === tabStop ? 0 : -1"
        :class="['layers__item', `layers__item--l${item.level}`, { 'layers__item--selected': item.cmsId === selected }]"
        @click="emit('select', item.cmsId)"
        @keydown="onKey($event, item)"
        @focus="focused = item.cmsId"
      >
        <span v-if="item.hasChildren" class="layers__twisty" aria-hidden="true" @click.stop="toggle(item)">{{ expanded.has(item.cmsId) ? '▾' : '▸' }}</span>
        <span class="layers__label">{{ item.label }}</span>
        <span v-if="item.part" class="badge layers__part">part</span>
      </li>
    </template>
  </ul>
</template>

<style scoped>
.layers {
  list-style: none;
  margin: 0;
  padding: 0;
}
.layers__item {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  min-height: 2rem;
  padding: 0.25rem 0.5rem;
  border-radius: 4px;
  cursor: pointer;
  border: 2px solid transparent;
}
.layers__item--l2 {
  padding-left: 1.75rem;
}
.layers__item:focus-visible {
  outline: 3px solid var(--focus, #0b5cad);
  outline-offset: 1px;
}
.layers__item--selected {
  border-color: currentColor;
  font-weight: 600;
}
.layers__twisty {
  display: inline-flex;
  justify-content: center;
  width: 1.5rem;
  min-height: 1.5rem;
  align-items: center;
}
.layers__label {
  flex: 1;
  overflow-wrap: anywhere;
}
.layers__part {
  font-size: 0.75rem;
}
</style>
