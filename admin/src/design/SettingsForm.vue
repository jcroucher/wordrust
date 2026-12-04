<script setup lang="ts">
// The inspector's Settings tab (E16a-05): the fields a section or block
// declares in its schema front-matter. A change is emitted on `change` (on
// blur or Enter for text), never per keystroke, so each edit is one undo step.
import type { Json, SettingDef } from './model'

const props = defineProps<{
  defs: SettingDef[]
  values: Record<string, Json> | undefined
  colors: string[]
  idPrefix: string
  error?: string
}>()
const emit = defineEmits<{ change: [key: string, value: Json | undefined] }>()

const fieldId = (key: string) => `${props.idPrefix}-${key}`
const current = (d: SettingDef): Json | undefined => props.values?.[d.key] ?? d.default ?? undefined
const isSet = (d: SettingDef) => props.values !== undefined && d.key in props.values

function text(d: SettingDef, e: Event) {
  const v = (e.target as HTMLInputElement).value
  if (v === String(current(d) ?? '')) return
  emit('change', d.key, v)
}

function number(d: SettingDef, e: Event) {
  const el = e.target as HTMLInputElement
  if (el.value === '' || Number.isNaN(el.valueAsNumber)) return
  if (el.valueAsNumber === current(d)) return
  emit('change', d.key, el.valueAsNumber)
}
</script>

<template>
  <div class="stack settings-form">
    <p v-if="!defs.length" class="muted">This has no settings.</p>
    <div v-for="d in defs" :key="d.key" class="field">
      <template v-if="d.type === 'bool'">
        <label class="check">
          <input
            :id="fieldId(d.key)"
            type="checkbox"
            :checked="current(d) === true"
            @change="emit('change', d.key, ($event.target as HTMLInputElement).checked)"
          />
          {{ d.label }}
        </label>
      </template>
      <template v-else>
        <label :for="fieldId(d.key)">{{ d.label }}</label>
        <select
          v-if="d.type === 'select'"
          :id="fieldId(d.key)"
          :value="current(d) as string"
          @change="emit('change', d.key, ($event.target as HTMLSelectElement).value)"
        >
          <option v-for="o in d.options ?? []" :key="o" :value="o">{{ o }}</option>
        </select>
        <select
          v-else-if="d.type === 'color-token'"
          :id="fieldId(d.key)"
          :value="current(d) as string"
          @change="emit('change', d.key, ($event.target as HTMLSelectElement).value)"
        >
          <option v-for="c in colors" :key="c" :value="c">{{ c }}</option>
        </select>
        <input
          v-else-if="d.type === 'range' || d.type === 'int'"
          :id="fieldId(d.key)"
          type="number"
          :min="d.min ?? undefined"
          :max="d.max ?? undefined"
          :value="current(d) as number"
          @change="number(d, $event)"
        />
        <p v-else-if="d.type === 'richtext'" :id="fieldId(d.key)" class="field__hint">
          Rich text in a template is edited with an AI change for now.
        </p>
        <input
          v-else
          :id="fieldId(d.key)"
          type="text"
          :maxlength="d.max ?? undefined"
          :value="(current(d) as string) ?? ''"
          @change="text(d, $event)"
          @keydown.enter.prevent="text(d, $event)"
        />
      </template>
      <button v-if="isSet(d)" type="button" class="btn btn--quiet btn--small" @click="emit('change', d.key, undefined)">
        Reset {{ d.label.toLowerCase() }} to the default
      </button>
    </div>
    <p v-if="error" class="field__error" role="alert">{{ error }}</p>
  </div>
</template>
