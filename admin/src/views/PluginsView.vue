<script setup lang="ts">
// WordPress plugins uploaded for conversion (E16c-08, E16c-09): what the
// scan found without running them, and the licensing gate. Source-informed
// conversion is open only to GPL and compatible plugins; any plugin can be
// rewritten spec-only (clean room) or declined. Converting needs the
// attestation. The server enforces all of it; this screen explains it.
import { computed, onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import { api, ApiError, type PluginConversion } from '../api'
import { announce } from '../store'

const items = ref<PluginConversion[]>([])
const attestation = ref('')
const specLicences = ref<string[]>([])
const error = ref('')
const selected = ref<PluginConversion | null>(null)
const uploading = ref(false)
const file = ref<File | null>(null)
/** Why the server refused the upload (too large, not a plugin, …). */
const uploadError = ref('')

// The decision form.
const mode = ref<'source-informed' | 'spec-only' | 'declined'>('spec-only')
const attest = ref(false)
const outLicence = ref('Apache-2.0')
const deciding = ref(false)
const fieldError = ref('')

const CLASS_LABEL: Record<string, string> = {
  gpl: 'GPL',
  gpl_compatible: 'GPL-compatible',
  proprietary: 'Proprietary',
  unknown: 'Unknown',
}

async function load() {
  try {
    const r = await api.pluginConversions()
    items.value = r.items
    attestation.value = r.attestation
    specLicences.value = r.spec_only_licences
    if (selected.value) selected.value = r.items.find((i) => i.id === selected.value!.id) ?? null
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the plugins.'
  }
}
onMounted(load)

const sourceAllowed = computed(() => {
  const l = selected.value?.licence
  return !!l && (l.class === 'gpl' || l.class === 'gpl_compatible') && !l.conflict
})
const gaps = computed(() => selected.value?.inventory.hooks.filter((h) => h.class.class === 'gap') ?? [])

function open(p: PluginConversion) {
  selected.value = p
  mode.value = p.decision ?? (sourceAllowed.value ? 'source-informed' : 'spec-only')
  attest.value = false
  fieldError.value = ''
}

async function uploadIt() {
  if (!file.value) return
  uploading.value = true
  error.value = ''
  uploadError.value = ''
  try {
    const p = await api.uploadPlugin(file.value)
    announce(`Scanned ${p.name}: ${CLASS_LABEL[p.licence.class]} licence, tier ${p.tier.tier}.`)
    await load()
    open(items.value.find((i) => i.id === p.id) ?? p)
  } catch (e) {
    if (e instanceof ApiError && e.fields?.plugin) uploadError.value = e.fields.plugin
    else error.value = e instanceof ApiError ? e.message : 'Could not upload it.'
  } finally {
    uploading.value = false
  }
}

const goldenCount = computed(() => Object.keys(selected.value?.goldens ?? {}).filter((k) => k !== 'setup.json' && k !== 'waivers.json').length)
const converting = ref(false)

async function attachGoldens(event: Event) {
  const list = (event.target as HTMLInputElement).files
  if (!selected.value || !list?.length) return
  try {
    const files: Record<string, unknown> = {}
    for (const f of Array.from(list)) files[f.name] = JSON.parse(await f.text())
    const p = await api.setPluginGoldens(selected.value.id, files)
    announce(`Attached ${Object.keys(files).length} golden files.`)
    selected.value = p
    await load()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Those files aren’t goldens (JSON from the oracle).'
  }
}

/** The conversion's change request ended without converting it: it can start again. */
const conversionEnded = computed(() =>
  ['failed', 'discarded', 'rolled_back'].includes(selected.value?.change_request_status ?? ''),
)
const endedLabel = computed(
  () =>
    ({ failed: 'failed', discarded: 'was discarded', rolled_back: 'was rolled back' })[
      selected.value?.change_request_status ?? ''
    ] ?? 'ended',
)

async function convert() {
  if (!selected.value) return
  converting.value = true
  try {
    const r = await api.convertPlugin(selected.value.id)
    announce(`Started change request ${r.change_request}.`)
    await load()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not start the conversion.'
  } finally {
    converting.value = false
  }
}

async function decide() {
  if (!selected.value) return
  deciding.value = true
  fieldError.value = ''
  error.value = ''
  try {
    const p = await api.decidePlugin(selected.value.id, { mode: mode.value, attest: attest.value, licence: mode.value === 'spec-only' ? outLicence.value : undefined })
    announce(p.decision === 'declined' ? `Declined ${p.name}.` : `Recorded: ${p.name} converts ${p.decision}.`)
    await load()
  } catch (e) {
    if (e instanceof ApiError) {
      fieldError.value = e.fields?.attest ?? e.fields?.licence ?? ''
      error.value = e.message
      announce(`Not recorded: ${e.message}`)
    } else {
      error.value = 'Could not reach the server.'
    }
  } finally {
    deciding.value = false
  }
}
</script>

<template>
  <div class="page-head">
    <h1>Plugins</h1>
  </div>
  <p class="muted">Convert a WordPress plugin into a module. It's scanned without being run; then you decide how it may be converted.</p>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

  <form class="card stack" @submit.prevent="uploadIt">
    <div class="field">
      <label for="pl-file">Plugin (.zip)</label>
      <input
        id="pl-file"
        type="file"
        accept=".zip,application/zip"
        :aria-invalid="uploadError ? 'true' : undefined"
        :aria-describedby="uploadError ? 'pl-file-err' : undefined"
        @change="(file = ($event.target as HTMLInputElement).files?.[0] ?? null), (uploadError = '')"
      />
      <p v-if="uploadError" id="pl-file-err" class="field__error" role="alert">{{ uploadError }}</p>
    </div>
    <p style="margin: 0"><button type="submit" class="btn btn--primary" :disabled="!file || uploading">Upload and scan</button></p>
  </form>

  <table v-if="items.length" class="list">
    <caption class="visually-hidden">Uploaded plugins</caption>
    <thead>
      <tr><th scope="col">Plugin</th><th scope="col">Licence</th><th scope="col">Tier</th><th scope="col">Decision</th><th scope="col"><span class="visually-hidden">Actions</span></th></tr>
    </thead>
    <tbody>
      <tr v-for="p in items" :key="p.id">
        <td>{{ p.name }} <span class="muted">{{ p.version }}</span></td>
        <td>{{ CLASS_LABEL[p.licence.class] }}<span v-if="p.licence.spdx"> ({{ p.licence.spdx }})</span></td>
        <td>{{ p.tier.tier }}</td>
        <td>{{ p.decision ?? 'Not decided' }}</td>
        <td><button type="button" class="btn btn--quiet" @click="open(p)">Open<span class="visually-hidden"> {{ p.name }}</span></button></td>
      </tr>
    </tbody>
  </table>

  <section v-if="selected" class="stack" aria-labelledby="pl-title">
    <h2 id="pl-title">{{ selected.name }} {{ selected.version }}</h2>

    <h3>Licence: {{ CLASS_LABEL[selected.licence.class] }}</h3>
    <p v-if="selected.licence.conflict" class="alert alert--warning">The plugin's licence evidence conflicts: a GPL notice beside proprietary terms. It's treated as not GPL.</p>
    <table class="list">
      <caption class="visually-hidden">Licence evidence</caption>
      <thead><tr><th scope="col">Where</th><th scope="col">What it says</th><th scope="col">Reads as</th></tr></thead>
      <tbody>
        <tr v-for="(e, i) in selected.licence.evidence" :key="i">
          <td>{{ e.source }}</td>
          <td style="overflow-wrap: anywhere">{{ e.text }}</td>
          <td>{{ CLASS_LABEL[e.class] ?? e.class }}<span v-if="e.spdx"> ({{ e.spdx }})</span></td>
        </tr>
        <tr v-if="!selected.licence.evidence.length"><td colspan="3" class="muted">Nothing in the plugin says what its licence is.</td></tr>
      </tbody>
    </table>

    <h3>What the scan found</h3>
    <ul>
      <li>Tier {{ selected.tier.tier }}: {{ selected.tier.reasons.join('; ') || 'no behaviour beyond hooks' }}.</li>
      <li>{{ selected.inventory.hooks.length }} hooks, {{ gaps.length }} with no faithful counterpart.</li>
      <li v-if="selected.inventory.licence_code.length">
        Licence-key or update code (never converted): {{ selected.inventory.licence_code.map((f) => f.name).join(', ') }}.
      </li>
      <li v-if="selected.inventory.remote.length">Remote services: {{ selected.inventory.remote.map((f) => f.name).join(', ') }}.</li>
    </ul>
    <details v-if="gaps.length">
      <summary>Hooks with no faithful counterpart ({{ gaps.length }})</summary>
      <ul>
        <li v-for="h in gaps" :key="h.at + h.name"><code>{{ h.name }}</code> ({{ h.at }}): {{ h.class.reason }}</li>
      </ul>
    </details>

    <form class="card stack" aria-labelledby="pl-gate" @submit.prevent="decide">
      <h3 id="pl-gate" style="margin: 0">How may it be converted?</h3>
      <fieldset class="stack" style="border: 0; padding: 0; margin: 0">
        <legend class="visually-hidden">Conversion mode</legend>
        <label class="check">
          <input v-model="mode" type="radio" value="source-informed" :disabled="!sourceAllowed" aria-describedby="pl-source-hint" />
          From its source (the module is {{ selected.licence.output ?? 'GPL' }}, with attribution)
        </label>
        <p id="pl-source-hint" class="field__hint">
          {{ sourceAllowed ? 'Open to GPL and GPL-compatible plugins.' : 'Not open to this plugin: its licence isn’t GPL or compatible. Choose spec-only or decline.' }}
        </p>
        <label class="check"><input v-model="mode" type="radio" value="spec-only" /> Spec-only: a clean-room rewrite from its behaviour, without its source</label>
        <label class="check"><input v-model="mode" type="radio" value="declined" /> Decline</label>
      </fieldset>
      <div v-if="mode === 'spec-only'" class="field">
        <label for="pl-licence">Licence of the module</label>
        <select id="pl-licence" v-model="outLicence">
          <option v-for="l in specLicences" :key="l">{{ l }}</option>
        </select>
      </div>
      <label v-if="mode !== 'declined'" class="check">
        <input v-model="attest" type="checkbox" :aria-invalid="!!fieldError" :aria-describedby="fieldError ? 'pl-attest-err' : undefined" /> {{ attestation }}
      </label>
      <p v-if="fieldError" id="pl-attest-err" class="field__error">{{ fieldError }}</p>
      <p style="margin: 0"><button type="submit" class="btn btn--primary" :disabled="deciding">Record the decision</button></p>
      <p v-if="selected.decision" class="muted" style="margin: 0">Recorded: {{ selected.decision }}<span v-if="selected.origin">, module licence {{ selected.origin.licence }}</span>.</p>
    </form>

    <section v-if="selected.decision === 'source-informed' || selected.decision === 'spec-only'" class="card stack" aria-labelledby="pl-convert">
      <h3 id="pl-convert" style="margin: 0">Convert it</h3>
      <div class="field">
        <label for="pl-goldens">Goldens recorded with the oracle (.json files)</label>
        <input id="pl-goldens" type="file" accept=".json,application/json" multiple aria-describedby="pl-goldens-hint" @change="attachGoldens" />
        <p id="pl-goldens-hint" class="field__hint">{{ goldenCount }} attached. The module must pass them; they go into its tests/goldens.</p>
      </div>
      <p v-if="selected.change_request && !conversionEnded" style="margin: 0">
        Converting in change request <RouterLink :to="`/changes/${selected.change_request}`">{{ selected.change_request }}</RouterLink>.
      </p>
      <template v-else>
        <p v-if="selected.change_request" style="margin: 0">
          The last attempt, change request <RouterLink :to="`/changes/${selected.change_request}`">{{ selected.change_request }}</RouterLink>, {{ endedLabel }}.
        </p>
        <p style="margin: 0">
          <button type="button" class="btn btn--primary" :disabled="converting" @click="convert">
            {{ selected.change_request ? 'Start the conversion again' : 'Start the conversion' }}
          </button>
        </p>
      </template>
    </section>
  </section>
</template>
