<script setup lang="ts">
// One module's settings form, generated from its manifest (E07-08). Secrets
// are write-only: the field starts empty, shows whether a value is set, and
// sends a value only when one is typed.
import { reactive, ref } from 'vue'
import { ApiError } from '../api'
import { siteApi, type ModuleField, type ModuleSettingsForm } from '../siteApi'
import { announce } from '../store'

const props = defineProps<{ form: ModuleSettingsForm }>()
const current = ref<ModuleSettingsForm>(props.form)
// eslint-disable-next-line @typescript-eslint/no-explicit-any -- form values of mixed types
const values = reactive<Record<string, any>>({})
const secrets = reactive<Record<string, string>>({})
const errors = ref<Record<string, string>>({})
const error = ref('')
const saving = ref(false)

function reset(form: ModuleSettingsForm) {
  current.value = form
  for (const f of form.fields) {
    if (f.type === 'secret') secrets[f.key] = ''
    else values[f.key] = f.value ?? (f.type === 'bool' ? false : '')
  }
}
reset(props.form)

const id = (f: ModuleField) => `module-${current.value.id}-${f.key}`

/** Sends the form, or only `only` (clearing a secret). */
async function save(only?: Record<string, unknown>) {
  saving.value = true
  error.value = ''
  errors.value = {}
  const body: Record<string, unknown> = {}
  for (const f of only ? [] : current.value.fields) {
    if (!f.supported) continue
    if (f.type === 'secret') {
      if (secrets[f.key]) body[f.key] = secrets[f.key]
    } else if (f.type === 'int') {
      const v = values[f.key]
      body[f.key] = v === '' || v === null ? null : Number(v)
    } else {
      body[f.key] = values[f.key]
    }
  }
  if (only) Object.assign(body, only)
  try {
    reset(await siteApi.updateModuleSettings(current.value.id, body))
    announce(`Settings for ${current.value.id} saved.`)
  } catch (e) {
    if (e instanceof ApiError && e.fields) errors.value = e.fields
    error.value = e instanceof ApiError ? e.message : 'The settings could not be saved.'
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <section class="card stack" :aria-labelledby="`module-${current.id}-heading`">
    <h3 :id="`module-${current.id}-heading`"><code>{{ current.id }}</code></h3>
    <p v-if="current.description" class="muted">{{ current.description }}</p>
    <form class="stack" @submit.prevent="save()">
      <div v-for="f in current.fields" :key="f.key" class="field">
        <template v-if="f.type === 'bool'">
          <input :id="id(f)" v-model="values[f.key]" type="checkbox" :disabled="!f.supported" />
          <label :for="id(f)">{{ f.label }}</label>
        </template>
        <template v-else>
          <label :for="id(f)">{{ f.label }}</label>
          <select v-if="f.type === 'select'" :id="id(f)" v-model="values[f.key]" :aria-describedby="f.help ? `${id(f)}-help` : undefined">
            <option v-for="o in f.options ?? []" :key="o" :value="o">{{ o }}</option>
          </select>
          <textarea v-else-if="f.type === 'textarea'" :id="id(f)" v-model="values[f.key]" rows="3" />
          <template v-else-if="f.type === 'secret'">
            <input
              :id="id(f)"
              v-model="secrets[f.key]"
              type="password"
              autocomplete="new-password"
              :placeholder="f.set ? 'Saved (hidden). Type to replace.' : 'Not set'"
              :aria-describedby="`${id(f)}-status`"
            />
            <p :id="`${id(f)}-status`" class="field__hint">
              {{ f.set ? 'A value is saved. It can’t be shown again.' : 'No value saved.' }} {{ f.help ?? '' }}
            </p>
            <button v-if="f.set" type="button" class="btn btn--quiet" :disabled="saving" @click="save({ [f.key]: null })">
              Clear {{ f.label }}
            </button>
          </template>
          <input
            v-else
            :id="id(f)"
            v-model="values[f.key]"
            :type="f.type === 'int' ? 'number' : f.type === 'url' ? 'url' : f.type === 'email' ? 'email' : 'text'"
            :min="f.min ?? undefined"
            :max="f.type === 'int' ? (f.max ?? undefined) : undefined"
            :disabled="!f.supported"
            :aria-describedby="f.help ? `${id(f)}-help` : undefined"
          />
        </template>
        <p v-if="f.help && f.type !== 'secret'" :id="`${id(f)}-help`" class="field__hint">{{ f.help }}</p>
        <p v-if="!f.supported" class="field__hint">This setting’s type ({{ f.type }}) can’t be edited here.</p>
        <p v-if="errors[f.key]" class="field__error">{{ errors[f.key] }}</p>
      </div>
      <p v-if="error" class="field__error" role="alert">{{ error }}</p>
      <div><button type="submit" class="btn" :disabled="saving">{{ saving ? 'Saving…' : `Save ${current.id} settings` }}</button></div>
    </form>
  </section>
</template>
