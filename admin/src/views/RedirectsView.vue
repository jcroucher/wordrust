<script setup lang="ts">
// Manual redirect rules (E04-10). Automatic redirects (slug changes, imports)
// are made by the server and aren't listed here.
import { onMounted, ref } from 'vue'
import { api, ApiError, type RedirectInput, type RedirectRule } from '../api'
import { announce } from '../store'

const rules = ref<RedirectRule[]>([])
const loading = ref(false)
const error = ref('')
const fieldErrors = ref<Record<string, string>>({})
const saving = ref(false)
const editing = ref<RedirectRule | null>(null)
const empty = (): RedirectInput => ({ source: '', match: 'exact', target: '', status_code: 301, note: '' })
const form = ref<RedirectInput>(empty())

async function load() {
  loading.value = true
  try {
    rules.value = await api.redirects()
    error.value = ''
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the redirects.'
  } finally {
    loading.value = false
  }
}
onMounted(load)

function edit(r: RedirectRule) {
  editing.value = r
  form.value = { source: r.source, match: r.match, target: r.target, status_code: r.status_code, note: r.note }
  fieldErrors.value = {}
  document.getElementById('rd-source')?.focus()
}
function cancel() {
  editing.value = null
  form.value = empty()
  fieldErrors.value = {}
}

async function submit() {
  saving.value = true
  error.value = ''
  fieldErrors.value = {}
  try {
    const body = { ...form.value, status_code: Number(form.value.status_code) as 301 | 302 }
    const r = editing.value ? await api.updateRedirect(editing.value.id, body) : await api.createRedirect(body)
    announce(`Saved the redirect from ${r.source}.`)
    cancel()
    await load()
  } catch (e) {
    if (e instanceof ApiError) {
      error.value = e.message
      fieldErrors.value = e.fields ?? (e.code === 'redirect_loop' || e.status === 409 ? { source: e.message } : {})
      announce(`Not saved: ${e.message}`)
    } else {
      error.value = 'Could not reach the server.'
    }
  } finally {
    saving.value = false
  }
}

async function remove(r: RedirectRule) {
  if (!window.confirm(`Delete the redirect from ${r.source}?`)) return
  try {
    await api.deleteRedirect(r.id)
    announce(`Deleted the redirect from ${r.source}.`)
    if (editing.value?.id === r.id) cancel()
    await load()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not delete it.'
  }
}

function err(name: string): string | undefined {
  return fieldErrors.value[name] ? `rd-${name}-err` : undefined
}
</script>

<template>
  <div class="page-head">
    <h1>Redirects</h1>
  </div>
  <p class="muted">Send visitors from an old address to a new one. Changing an item's slug adds a redirect automatically; add your own here. A page at the same address always wins.</p>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

  <div class="grid-2">
    <div>
      <table class="list">
        <caption class="visually-hidden">Redirect rules</caption>
        <thead>
          <tr>
            <th scope="col">From</th>
            <th scope="col">To</th>
            <th scope="col">Type</th>
            <th scope="col"><span class="visually-hidden">Actions</span></th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="r in rules" :key="r.id">
            <td><code>{{ r.source }}</code><span v-if="r.match === 'prefix'" class="muted"> and below</span><div v-if="r.note" class="muted">{{ r.note }}</div></td>
            <td style="overflow-wrap: anywhere"><code>{{ r.target }}</code></td>
            <td>{{ r.status_code === 301 ? 'Permanent (301)' : 'Temporary (302)' }}</td>
            <td class="toolbar-row" style="margin: 0">
              <button type="button" class="btn btn--quiet" @click="edit(r)">Edit<span class="visually-hidden"> the redirect from {{ r.source }}</span></button>
              <button type="button" class="btn btn--quiet btn--danger" @click="remove(r)">Delete<span class="visually-hidden"> the redirect from {{ r.source }}</span></button>
            </td>
          </tr>
          <tr v-if="!loading && !rules.length">
            <td colspan="4" class="muted">No redirects yet.</td>
          </tr>
        </tbody>
      </table>
    </div>

    <form class="card stack" novalidate @submit.prevent="submit">
      <h2 style="margin-top: 0">{{ editing ? 'Edit redirect' : 'Add a redirect' }}</h2>
      <div class="field">
        <label for="rd-source">From (path on this site)</label>
        <input id="rd-source" v-model="form.source" type="text" placeholder="/old-page" required :aria-invalid="!!fieldErrors.source" :aria-describedby="err('source')" />
        <p v-if="fieldErrors.source" id="rd-source-err" class="field__error">{{ fieldErrors.source }}</p>
      </div>
      <div class="field">
        <label for="rd-match">Match</label>
        <select id="rd-match" v-model="form.match" aria-describedby="rd-match-hint">
          <option value="exact">Exactly this path</option>
          <option value="prefix">This path and everything below it</option>
        </select>
        <p id="rd-match-hint" class="field__hint">With “everything below”, /old/a goes to the target followed by /a.</p>
      </div>
      <div class="field">
        <label for="rd-target">To</label>
        <input id="rd-target" v-model="form.target" type="text" placeholder="/new-page or https://…" required :aria-invalid="!!fieldErrors.target" :aria-describedby="err('target')" />
        <p v-if="fieldErrors.target" id="rd-target-err" class="field__error">{{ fieldErrors.target }}</p>
      </div>
      <div class="field">
        <label for="rd-status">Type</label>
        <select id="rd-status" v-model.number="form.status_code">
          <option :value="301">Permanent (301)</option>
          <option :value="302">Temporary (302)</option>
        </select>
      </div>
      <div class="field">
        <label for="rd-note">Note (optional)</label>
        <input id="rd-note" v-model="form.note" type="text" />
      </div>
      <div class="toolbar-row" style="margin: 0">
        <button type="submit" class="btn btn--primary" :disabled="saving">{{ editing ? 'Save' : 'Add redirect' }}</button>
        <button v-if="editing" type="button" class="btn" @click="cancel">Cancel</button>
      </div>
    </form>
  </div>
</template>
