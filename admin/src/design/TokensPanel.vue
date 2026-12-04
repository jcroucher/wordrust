<script setup lang="ts">
// The tokens drawer (E16a-06): the theme's global colour, type, spacing,
// radius and breakpoint tokens. A change shows how many sections it affects
// and warns when text drops below AA contrast on its background.
import { computed } from 'vue'
import { contrastWarnings, parseHex, tokenList, tokenUses, type DesignState, type SectionTypeDef } from './model'

const props = defineProps<{ state: DesignState; types: SectionTypeDef[] }>()
const emit = defineEmits<{ set: [path: string[], value: string] }>()

const groups = computed(() => {
  const by = new Map<string, ReturnType<typeof tokenList>>()
  for (const t of tokenList(props.state.tokens)) {
    const title = t.path[0] === 'color' ? `Colours (${t.path[1]})` : t.path.length > 1 ? t.path[0] : 'Other'
    if (!by.has(title)) by.set(title, [])
    by.get(title)!.push(t)
  }
  return [...by.entries()].map(([title, tokens]) => ({ title, tokens }))
})
const warnings = computed(() => contrastWarnings(props.state.tokens))
const fieldId = (path: string[]) => `token-${path.join('-')}`

function commit(path: string[], current: string, e: Event) {
  const v = (e.target as HTMLInputElement).value.trim()
  if (v && v !== current) emit('set', path, v)
}
</script>

<template>
  <div class="stack tokens-panel">
    <div v-if="warnings.length" class="alert alert--warning" role="status">
      <p>Some text would be hard to read:</p>
      <ul>
        <li v-for="w in warnings" :key="w">{{ w }}</li>
      </ul>
    </div>
    <fieldset v-for="g in groups" :key="g.title" class="tokens-panel__group">
      <legend>{{ g.title }}</legend>
      <div v-for="t in g.tokens" :key="t.path.join('.')" class="field tokens-panel__token">
        <label :for="fieldId(t.path)">{{ t.path.slice(t.path[0] === 'color' ? 2 : 1).join('.') || t.path[0] }}</label>
        <div class="tokens-panel__inputs">
          <input
            v-if="parseHex(t.value)"
            type="color"
            :value="t.value"
            :aria-label="`${t.name} colour picker`"
            @change="commit(t.path, t.value, $event)"
          />
          <input :id="fieldId(t.path)" type="text" :value="t.value" :aria-describedby="`${fieldId(t.path)}-uses`" @change="commit(t.path, t.value, $event)" />
        </div>
        <p :id="`${fieldId(t.path)}-uses`" class="field__hint">
          <code>--{{ t.name }}</code>
          <template v-if="tokenUses(state, types, t.name)"> · affects {{ tokenUses(state, types, t.name) }} section(s) directly</template>
        </p>
      </div>
    </fieldset>
  </div>
</template>

<style scoped>
.tokens-panel__group {
  border: 1px solid var(--border, #d0d7de);
  border-radius: 6px;
  padding: 0.5rem 0.75rem;
}
.tokens-panel__group legend {
  font-weight: 600;
  padding: 0 0.25rem;
  text-transform: capitalize;
}
.tokens-panel__inputs {
  display: flex;
  gap: 0.5rem;
  align-items: center;
}
.tokens-panel__inputs input[type='color'] {
  width: 2.5rem;
  min-height: 2rem;
  padding: 0;
}
</style>
