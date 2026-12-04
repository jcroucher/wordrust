<script setup lang="ts">
// E06-10: choose the site's theme. Switching creates and deploys a release
// (no restart); it's rolled back from Releases like any other release.
import { computed, onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import { ApiError } from '../api'
import { siteApi, type ThemeList, type ThemeSwitch } from '../siteApi'
import { announce } from '../store'
import { useStepUp } from '../stepUp'

const list = ref<ThemeList | null>(null)
const choice = ref('')
const error = ref('')
const switchError = ref('')
const switching = ref(false)
const done = ref<ThemeSwitch | null>(null)
const stepUp = useStepUp()
const importFile = ref<File | null>(null)
const importing = ref(false)
const importError = ref('')
const imported = ref<string | null>(null)

function chooseImport(e: Event) {
  importFile.value = (e.target as HTMLInputElement).files?.[0] ?? null
}

async function importTheme() {
  if (!importFile.value) {
    importError.value = 'Choose a theme .zip to upload.'
    return
  }
  importing.value = true
  importError.value = ''
  imported.value = null
  try {
    imported.value = (await siteApi.importTheme(importFile.value)).change_request
    announce('Theme uploaded. It is being converted into a change request.')
  } catch (e) {
    importError.value = e instanceof ApiError ? (e.fields?.theme ?? e.message) : 'The theme could not be uploaded.'
  } finally {
    importing.value = false
  }
}

const chosen = computed(() => list.value?.items.find((t) => t.id === choice.value) ?? null)

async function load() {
  error.value = ''
  try {
    list.value = await siteApi.themes()
    choice.value = list.value.active ?? list.value.items[0]?.id ?? ''
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Themes could not be loaded.'
  }
}

async function apply() {
  if (!chosen.value || chosen.value.active) return
  switching.value = true
  switchError.value = ''
  done.value = null
  try {
    await stepUp.ensure()
    done.value = await siteApi.switchTheme(chosen.value.id)
    announce(`${chosen.value.name} is now the site’s theme.`)
    await load()
  } catch (e) {
    switchError.value = stepUp.message(e, 'The theme could not be switched.')
  } finally {
    switching.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="page-head">
    <h1>Appearance</h1>
  </div>
  <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>

  <form v-if="list" class="stack" @submit.prevent="apply">
    <fieldset class="themes">
      <legend>Theme</legend>
      <p class="field__hint" id="themes-hint">
        Switching creates a release: the whole site changes at once, with no restart, and you can roll it back from
        <RouterLink to="/releases">Releases</RouterLink>.
      </p>
      <div v-for="t in list.items" :key="t.id" class="card theme-option">
        <input :id="`theme-${t.id}`" v-model="choice" type="radio" name="theme" :value="t.id" aria-describedby="themes-hint" />
        <label :for="`theme-${t.id}`">
          <strong>{{ t.name }}</strong>
          <span v-if="t.active" class="badge badge--published">Active</span>
          <span class="muted"> · version {{ t.version }} · {{ t.source === 'site' ? 'from the site repository' : 'bundled' }}</span>
          <span v-if="t.description" class="theme-option__desc">{{ t.description }}</span>
        </label>
      </div>
    </fieldset>
    <div v-if="chosen && !chosen.active && stepUp.needsPassword.value" class="field">
      <label for="appearance-password">Your password</label>
      <input id="appearance-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" aria-describedby="appearance-password-hint" />
      <p id="appearance-password-hint" class="field__hint">Releasing a change needs your password again.</p>
    </div>
    <p v-if="switchError" class="field__error" role="alert">{{ switchError }}</p>
    <p v-if="done" class="alert alert--success" role="status">
      Switched. Release <code>{{ done.release_id.slice(0, 8) }}</code> is live.
    </p>
    <div>
      <button type="submit" class="btn btn--primary" :disabled="switching || !chosen || chosen.active">
        {{ switching ? 'Releasing…' : chosen?.active ? 'This theme is active' : `Switch to ${chosen?.name ?? 'theme'}` }}
      </button>
    </div>
  </form>

  <section class="stack import-theme" aria-labelledby="import-h">
    <h2 id="import-h">Import a WordPress theme</h2>
    <p class="field__hint" id="import-hint">
      Upload a block theme as a .zip. It's converted into a wordrust theme in a change request, with a report of what
      came across; nothing in the theme runs. Review and approve it, then switch to it here.
    </p>
    <form class="stack" @submit.prevent="importTheme">
      <div class="field">
        <label for="import-file">Theme .zip</label>
        <input id="import-file" type="file" accept=".zip,application/zip" aria-describedby="import-hint" @change="chooseImport" />
      </div>
      <p v-if="importError" class="field__error" role="alert">{{ importError }}</p>
      <p v-if="imported" class="alert alert--success" role="status">
        Uploaded. Follow the conversion in <RouterLink :to="`/changes/${imported}`">its change request</RouterLink>.
      </p>
      <div>
        <button type="submit" class="btn" :disabled="importing">{{ importing ? 'Uploading…' : 'Import theme' }}</button>
      </div>
    </form>
  </section>
</template>

<style scoped>
.themes {
  border: 0;
  padding: 0;
  margin: 0;
}
.themes legend {
  font-weight: 600;
  margin-bottom: 0.5rem;
}
.theme-option {
  display: flex;
  gap: 0.75rem;
  align-items: flex-start;
  margin-top: 0.75rem;
}
.theme-option input {
  margin-top: 0.3rem;
}
.import-theme {
  margin-top: 2rem;
}
.theme-option__desc {
  display: block;
  margin-top: 0.25rem;
}
</style>
