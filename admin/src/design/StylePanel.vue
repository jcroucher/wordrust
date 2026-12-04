<script setup lang="ts">
// The inspector's Style tab (E16a-06): scoped overrides for the selection at
// the current breakpoint. Values pick tokens first; lengths may also be
// typed (px, rem, em, %, ch, vw, vh). Colours are tokens only, so the
// contrast checks still see every colour. An inherited value shows where it
// comes from (a narrower breakpoint, or the theme).
import { computed } from 'vue'
import { effective, type Overrides } from './model'

const props = defineProps<{
  cmsId: string
  breakpoint: string
  breakpoints: { name: string; width: string }[]
  overrides: Overrides
  properties: string[]
  tokenNames: string[]
  error?: string
}>()
const emit = defineEmits<{ set: [property: string, value: string | null] }>()

const KEYWORDS: Record<string, string[]> = {
  'text-align': ['start', 'center', 'end', 'left', 'right', 'justify'],
  'text-transform': ['none', 'uppercase', 'lowercase', 'capitalize'],
  'border-style': ['none', 'solid', 'dashed', 'dotted'],
  display: ['none', 'block', 'flex', 'grid', 'inline-block'],
  'font-weight': ['100', '200', '300', '400', '500', '600', '700', '800', '900'],
}
const TOKEN_ONLY: Record<string, string> = {
  color: 'color',
  'background-color': 'color',
  'border-color': 'color',
  'font-family': 'font',
  'box-shadow': 'shadow',
}
/** Which token groups suggest values for a length property. */
const LENGTH_GROUPS: Record<string, string[]> = {
  'font-size': ['size'],
  'border-radius': ['radius'],
  'max-width': ['measure', 'wide', 'layout'],
}
const GROUPS: { title: string; props: string[] }[] = [
  { title: 'Spacing', props: ['padding-block', 'padding-inline', 'margin-block', 'margin-inline', 'gap', 'max-width'] },
  { title: 'Colour', props: ['color', 'background-color', 'border-color'] },
  { title: 'Type', props: ['font-family', 'font-size', 'font-weight', 'line-height', 'letter-spacing', 'text-align', 'text-transform'] },
  { title: 'Border', props: ['border-width', 'border-style', 'border-radius', 'box-shadow'] },
  { title: 'Visibility', props: ['display'] },
]

const LABELS: Record<string, string> = {
  'padding-block': 'Padding, top and bottom',
  'padding-inline': 'Padding, sides',
  'margin-block': 'Margin, top and bottom',
  'margin-inline': 'Margin, sides',
  gap: 'Gap between items',
  'max-width': 'Maximum width',
  color: 'Text colour',
  'background-color': 'Background colour',
  'border-color': 'Border colour',
  'font-family': 'Font',
  'font-size': 'Text size',
  'font-weight': 'Weight',
  'line-height': 'Line height',
  'letter-spacing': 'Letter spacing',
  'text-align': 'Alignment',
  'text-transform': 'Capitals',
  'border-width': 'Border width',
  'border-style': 'Border style',
  'border-radius': 'Corner radius',
  'box-shadow': 'Shadow',
  display: 'Display (none hides it here)',
}

const groups = computed(() =>
  GROUPS.map((g) => ({ ...g, props: g.props.filter((p) => props.properties.includes(p) && (TOKEN_ONLY[p] !== 'shadow' || tokensOf('shadow').length)) })).filter(
    (g) => g.props.length,
  ),
)

const bpLabel = computed(() => {
  if (props.breakpoint === 'base') return 'all widths'
  const w = props.breakpoints.find((b) => b.name === props.breakpoint)?.width
  return `${w ?? props.breakpoint} and wider`
})

/** Token references for a group: `{space.4}` for `space-4`. */
function tokensOf(group: string): { ref: string; name: string }[] {
  return props.tokenNames
    .filter((n) => n === group || n.startsWith(`${group}-`))
    .map((n) => ({ name: n, ref: n === group ? `{${n}}` : `{${group}.${n.slice(group.length + 1)}}` }))
}

function suggestions(prop: string): { ref: string; name: string }[] {
  const groups = LENGTH_GROUPS[prop] ?? ['space']
  return groups.flatMap(tokensOf)
}

const fieldId = (p: string) => `style-${p}`
const own = (p: string) => props.overrides[props.cmsId]?.[props.breakpoint]?.[p]
function inherited(p: string): string {
  const e = effective(props.overrides, props.breakpoints, props.cmsId, props.breakpoint, p)
  if (e.from === props.breakpoint || e.value === null) return 'Theme default'
  return `${e.value} (from ${e.from === 'base' ? 'all widths' : e.from})`
}

function commit(p: string, e: Event) {
  const v = (e.target as HTMLInputElement | HTMLSelectElement).value.trim()
  if ((own(p) ?? '') === v) return
  emit('set', p, v === '' ? null : v)
}
</script>

<template>
  <div class="stack style-panel">
    <p class="field__hint">Applies to this element at {{ bpLabel }}.</p>
    <fieldset v-for="g in groups" :key="g.title" class="style-panel__group">
      <legend>{{ g.title }}</legend>
      <div v-for="p in g.props" :key="p" class="field">
        <label :for="fieldId(p)">{{ LABELS[p] ?? p }}</label>
        <select v-if="TOKEN_ONLY[p] || KEYWORDS[p]" :id="fieldId(p)" :value="own(p) ?? ''" :aria-describedby="`${fieldId(p)}-from`" @change="commit(p, $event)">
          <option value="">{{ inherited(p) }}</option>
          <template v-if="TOKEN_ONLY[p]">
            <option v-for="t in tokensOf(TOKEN_ONLY[p])" :key="t.ref" :value="t.ref">{{ t.name }}</option>
          </template>
          <template v-else>
            <option v-for="k in KEYWORDS[p]" :key="k" :value="k">{{ k }}</option>
          </template>
        </select>
        <template v-else>
          <input
            :id="fieldId(p)"
            type="text"
            :list="`${fieldId(p)}-tokens`"
            :value="own(p) ?? ''"
            :placeholder="inherited(p)"
            :aria-describedby="`${fieldId(p)}-from`"
            @change="commit(p, $event)"
            @keydown.enter.prevent="commit(p, $event)"
          />
          <datalist :id="`${fieldId(p)}-tokens`">
            <option v-for="t in suggestions(p)" :key="t.ref" :value="t.ref">{{ t.name }}</option>
          </datalist>
        </template>
        <p :id="`${fieldId(p)}-from`" class="field__hint">
          {{ own(p) !== undefined ? `Set at ${bpLabel}.` : `Now: ${inherited(p)}.` }}
        </p>
      </div>
    </fieldset>
    <p v-if="error" class="field__error" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.style-panel__group {
  border: 1px solid var(--border, #d0d7de);
  border-radius: 6px;
  padding: 0.5rem 0.75rem;
}
.style-panel__group legend {
  font-weight: 600;
  padding: 0 0.25rem;
}
</style>
