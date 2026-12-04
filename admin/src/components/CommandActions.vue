<script setup lang="ts">
// Module commands as admin actions (E07-04). The server lists only commands the
// signed-in user may run (and refuses the rest on POST too); each one gets a
// form generated from its declared input fields.
import { ref, watch } from 'vue'
import { api, ApiError, type CommandAction, type CommandField, type ObjectSummary } from '../api'
import { announce } from '../store'

const props = defineProps<{
  /** The type whose screen this is. */
  type: string
  /** On an edit screen: the object, which prefills the command's target field. */
  objectId?: string | null
}>()

const actions = ref<CommandAction[]>([])
const open = ref<string | null>(null)
const values = ref<Record<string, unknown>>({})
const refOptions = ref<Record<string, ObjectSummary[]>>({})
const running = ref(false)
const result = ref<{ name: string; ok: boolean; message: string } | null>(null)
const fieldErrors = ref<Record<string, string>>({})

async function load() {
  actions.value = []
  open.value = null
  result.value = null
  try {
    actions.value = await api.commands(props.type)
  } catch {
    // Actions are optional; the screen works without them.
  }
}
watch(() => props.type, load, { immediate: true })

/** The target field is fixed to this object on an edit screen. */
function fixed(a: CommandAction, f: CommandField): boolean {
  return !!props.objectId && a.target_field === f.name
}

async function toggle(a: CommandAction) {
  result.value = null
  fieldErrors.value = {}
  if (open.value === a.name) {
    open.value = null
    return
  }
  open.value = a.name
  const v: Record<string, unknown> = {}
  for (const f of a.fields) {
    if (fixed(a, f)) v[f.name] = props.objectId
    else if (f.type === 'bool') v[f.name] = false
    else v[f.name] = ''
  }
  values.value = v
  for (const f of a.fields) {
    if (f.type === 'ref' && f.to && !fixed(a, f) && !refOptions.value[f.to]) {
      try {
        refOptions.value = { ...refOptions.value, [f.to]: (await api.listObjects(f.to, { limit: 100 })).items }
      } catch {
        refOptions.value = { ...refOptions.value, [f.to]: [] }
      }
    }
  }
}

function input(a: CommandAction): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const f of a.fields) {
    let v = values.value[f.name]
    if (v === '' || v === undefined || v === null) {
      if (f.type === 'bool') v = false
      else continue
    }
    if (f.type === 'int') v = Number(v)
    out[f.name] = v
  }
  return out
}

async function run(a: CommandAction) {
  fieldErrors.value = {}
  const missing = a.fields.filter((f) => f.required && f.type !== 'bool' && (values.value[f.name] === '' || values.value[f.name] == null))
  if (missing.length) {
    fieldErrors.value = Object.fromEntries(missing.map((f) => [f.name, 'Required.']))
    return
  }
  if (a.destructive && !window.confirm(`${a.label}: this can't be undone. Continue?`)) return
  running.value = true
  result.value = null
  try {
    await api.runCommand(a.name, input(a))
    result.value = { name: a.name, ok: true, message: `${a.label}: done.` }
    open.value = null
  } catch (e) {
    const message = e instanceof ApiError ? e.message : 'Could not reach the server.'
    if (e instanceof ApiError && e.fields) fieldErrors.value = e.fields
    result.value = { name: a.name, ok: false, message: `${a.label} failed: ${message}` }
  } finally {
    running.value = false
    if (result.value) announce(result.value.message)
  }
}

const fid = (a: CommandAction, f: CommandField) => `cmd-${a.name.replace(/[^a-z0-9]/gi, '-')}-${f.name}`
const flabel = (f: CommandField) => f.label ?? f.name.replace(/_/g, ' ').replace(/^./, (x) => x.toUpperCase())
</script>

<template>
  <section v-if="actions.length" class="card command-actions" aria-labelledby="command-actions-h">
    <h2 id="command-actions-h">Actions</h2>
    <p v-if="result" :class="['alert', result.ok ? 'alert--success' : 'alert--error']" :role="result.ok ? 'status' : 'alert'">{{ result.message }}</p>
    <ul class="command-list">
      <li v-for="a in actions" :key="a.name">
        <button
          type="button"
          class="btn"
          :class="{ 'btn--danger': a.destructive }"
          :aria-expanded="open === a.name"
          :aria-controls="`cmd-form-${a.name.replace(/[^a-z0-9]/gi, '-')}`"
          @click="toggle(a)"
        >
          {{ a.label }}
        </button>
        <form v-if="open === a.name" :id="`cmd-form-${a.name.replace(/[^a-z0-9]/gi, '-')}`" class="command-form" novalidate @submit.prevent="run(a)">
          <template v-for="f in a.fields" :key="f.name">
            <p v-if="fixed(a, f)" class="field__hint">{{ flabel(f) }}: this item.</p>
            <div v-else-if="f.type === 'bool'" class="field">
              <label class="check"><input :id="fid(a, f)" v-model="values[f.name]" type="checkbox" /> {{ flabel(f) }}</label>
            </div>
            <div v-else class="field">
              <label :for="fid(a, f)">{{ flabel(f) }}<span v-if="f.required" aria-hidden="true"> *</span></label>
              <select v-if="f.type === 'ref'" :id="fid(a, f)" v-model="values[f.name]" :required="f.required" :aria-invalid="!!fieldErrors[f.name]" :aria-describedby="fieldErrors[f.name] ? fid(a, f) + '-err' : undefined">
                <option value="">(choose)</option>
                <option v-for="o in refOptions[f.to ?? ''] ?? []" :key="o.id" :value="o.id">{{ o.title || '(no title)' }}</option>
              </select>
              <select v-else-if="f.type === 'enum'" :id="fid(a, f)" v-model="values[f.name]" :required="f.required" :aria-invalid="!!fieldErrors[f.name]" :aria-describedby="fieldErrors[f.name] ? fid(a, f) + '-err' : undefined">
                <option value="">(choose)</option>
                <option v-for="o in f.options ?? []" :key="o" :value="o">{{ o }}</option>
              </select>
              <textarea v-else-if="f.type === 'textarea'" :id="fid(a, f)" :value="String(values[f.name] ?? '')" @input="values[f.name] = ($event.target as HTMLTextAreaElement).value" rows="3" :required="f.required" :maxlength="f.max ?? undefined" :aria-invalid="!!fieldErrors[f.name]" :aria-describedby="fieldErrors[f.name] ? fid(a, f) + '-err' : undefined" />
              <input
                v-else
                :id="fid(a, f)"
                v-model="values[f.name]"
                :type="f.type === 'int' ? 'number' : f.type === 'datetime' ? 'datetime-local' : ['date', 'email', 'url'].includes(f.type) ? f.type : 'text'"
                :min="f.type === 'int' ? (f.min ?? undefined) : undefined"
                :max="f.type === 'int' ? (f.max ?? undefined) : undefined"
                :required="f.required"
                :aria-invalid="!!fieldErrors[f.name]"
                :aria-describedby="fieldErrors[f.name] ? fid(a, f) + '-err' : undefined"
              />
              <p v-if="f.help" class="field__hint">{{ f.help }}</p>
              <p v-if="fieldErrors[f.name]" :id="fid(a, f) + '-err'" class="field__error">{{ fieldErrors[f.name] }}</p>
            </div>
          </template>
          <div class="toolbar-row" style="margin: 0">
            <button type="submit" class="btn btn--primary" :disabled="running">{{ running ? 'Running…' : `Run ${a.label}` }}</button>
            <button type="button" class="btn btn--quiet" @click="open = null">Cancel</button>
          </div>
        </form>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.command-actions h2 {
  font-size: 1rem;
  margin: 0 0 0.5rem;
}
.command-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  gap: 0.5rem;
}
.command-form {
  margin-top: 0.5rem;
}
</style>
