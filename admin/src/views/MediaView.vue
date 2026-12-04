<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api, ApiError, mediaUrl, missingAlt, type Media } from '../api'
import { announce } from '../store'

const items = ref<Media[]>([])
const next = ref<string | null>(null)
const selected = ref<Media | null>(null)
const alt = ref('')
const caption = ref('')
const isPrivate = ref(false)
/** Focal point in percent (0–100), or null for the centre. */
const focalX = ref<number | null>(null)
const focalY = ref<number | null>(null)
const uploadPrivate = ref(false)
const signedLink = ref('')
const error = ref('')
const uploadWarnings = ref<string[]>([])
const busy = ref(false)

const isImage = computed(() => !!selected.value?.mime.startsWith('image/'))
const altMissing = computed(() => isImage.value && !alt.value.trim())
/** Ticking "Private" on a file that is public now: cached copies can't be recalled. */
const unpublishing = computed(() => !!selected.value && !selected.value.private && isPrivate.value)

async function load(cursor: string | null = null) {
  error.value = ''
  try {
    const page = await api.listMedia(cursor)
    items.value = cursor ? [...items.value, ...page.items] : page.items
    next.value = page.next_cursor
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load media.'
  }
}

async function upload(e: Event) {
  const input = e.target as HTMLInputElement
  const files = Array.from(input.files ?? [])
  busy.value = true
  uploadWarnings.value = []
  let ok = 0
  for (const f of files) {
    try {
      const m = await api.uploadMedia(f, { private: uploadPrivate.value })
      items.value = [m, ...items.value.filter((x) => x.id !== m.id)]
      if (m.already_public) {
        uploadWarnings.value.push(`${f.name}: ${m.warning ?? 'This exact file is already in the library as a public file, so it is public, not private.'}`)
      }
      ok++
    } catch (err) {
      error.value = err instanceof ApiError ? `${f.name}: ${err.message}` : `${f.name}: upload failed.`
    }
  }
  busy.value = false
  input.value = ''
  announce(`${ok} file${ok === 1 ? '' : 's'} uploaded.`)
}

function select(m: Media) {
  selected.value = m
  alt.value = m.alt ?? ''
  caption.value = m.caption ?? ''
  isPrivate.value = !!m.private
  focalX.value = m.focal ? Math.round(m.focal.x * 100) : null
  focalY.value = m.focal ? Math.round(m.focal.y * 100) : null
  signedLink.value = ''
}

function clamp(n: number): number {
  return Math.min(100, Math.max(0, Math.round(n)))
}

/** Click on the preview sets the focal point. The number inputs do the same from the keyboard. */
function pickFocal(e: MouseEvent) {
  const box = (e.currentTarget as HTMLElement).getBoundingClientRect()
  if (!box.width || !box.height) return
  focalX.value = clamp(((e.clientX - box.left) / box.width) * 100)
  focalY.value = clamp(((e.clientY - box.top) / box.height) * 100)
}

function clearFocal() {
  focalX.value = null
  focalY.value = null
}

async function saveDetails() {
  if (!selected.value) return
  const focal = focalX.value === null || focalY.value === null ? null : { x: clamp(focalX.value) / 100, y: clamp(focalY.value) / 100 }
  try {
    const m = await api.updateMedia(selected.value.id, { alt: alt.value, caption: caption.value, private: isPrivate.value, focal })
    items.value = items.value.map((x) => (x.id === m.id ? m : x))
    select(m)
    announce('Media details saved.')
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not save.'
  }
}

async function makeLink() {
  if (!selected.value) return
  try {
    const { url } = await api.signedMediaUrl(selected.value.id, 3600)
    signedLink.value = url
    announce('Link created. It works for one hour.')
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not create a link.'
  }
}

function size(bytes: number): string {
  return bytes > 1048576 ? `${(bytes / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`
}

onMounted(() => load())
</script>

<template>
  <div class="page-head">
    <h1>Media</h1>
    <div class="upload">
      <label for="media-upload">Upload files</label>
      <input id="media-upload" type="file" multiple accept="image/*,application/pdf,video/mp4,video/webm,audio/mpeg" :disabled="busy" @change="upload" />
      <label class="check check--lg"><input v-model="uploadPrivate" type="checkbox" /> Private</label>
      <span v-if="busy" class="muted"> Uploading…</span>
    </div>
  </div>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
  <div v-if="uploadWarnings.length" class="alert alert--warning" role="status" data-testid="upload-warning">
    <p v-for="w in uploadWarnings" :key="w" style="margin: 0">{{ w }}</p>
  </div>
  <div class="grid-2">
    <div>
      <p v-if="!items.length" class="muted">No media yet.</p>
      <ul class="media-grid">
        <li v-for="m in items" :key="m.id">
          <button type="button" :aria-pressed="selected?.id === m.id" @click="select(m)">
            <img :src="mediaUrl(m)" :alt="m.alt ?? ''" loading="lazy" />
            <span class="media-name">{{ m.filename }}</span>
            <span v-if="missingAlt(m)" class="badge badge--warning">No alt text</span>
            <span v-if="m.private" class="badge">Private</span>
          </button>
        </li>
      </ul>
      <button v-if="next" type="button" class="btn" style="margin-top: 1rem" @click="load(next)">Load more</button>
    </div>
    <aside v-if="selected" class="card" aria-label="Media details">
      <h2 style="margin-top: 0; overflow-wrap: anywhere">{{ selected.filename }}</h2>
      <p class="muted">
        {{ selected.mime }} · {{ size(selected.bytes) }}<template v-if="selected.width"> · {{ selected.width }}×{{ selected.height }}</template>
      </p>
      <form @submit.prevent="saveDetails">
        <div class="field">
          <label for="media-alt">Alt text</label>
          <textarea id="media-alt" v-model="alt" rows="2" :aria-describedby="altMissing ? 'media-alt-warning media-alt-hint' : 'media-alt-hint'"></textarea>
          <p v-if="altMissing" id="media-alt-warning" class="alert alert--warning" data-testid="alt-warning">
            This image has no alt text. Screen reader users won't know what it shows.
          </p>
          <p id="media-alt-hint" class="field__hint">Describe the image for people who can't see it. Leave empty if it's decorative.</p>
        </div>
        <div class="field">
          <label for="media-caption">Caption</label>
          <input id="media-caption" v-model="caption" type="text" />
        </div>
        <fieldset v-if="isImage && selected.width" class="field focal" style="border: 0; padding: 0; margin: 0 0 1rem">
          <legend style="font-weight: 600">Focal point</legend>
          <p id="focal-hint" class="field__hint">The part of the image to keep in view when it's cropped. Click the image, or enter percentages.</p>
          <div class="focal__frame" @click="pickFocal">
            <img :src="mediaUrl(selected)" alt="" class="focal__img" />
            <span v-if="focalX !== null && focalY !== null" class="focal__dot" :style="{ left: focalX + '%', top: focalY + '%' }" aria-hidden="true"></span>
          </div>
          <div class="toolbar-row">
            <label for="focal-x">Across (%)</label>
            <input id="focal-x" v-model.number="focalX" type="number" min="0" max="100" step="1" style="width: 5rem" aria-describedby="focal-hint" />
            <label for="focal-y">Down (%)</label>
            <input id="focal-y" v-model.number="focalY" type="number" min="0" max="100" step="1" style="width: 5rem" aria-describedby="focal-hint" />
            <button v-if="focalX !== null" type="button" class="btn btn--quiet" @click="clearFocal">Clear</button>
          </div>
        </fieldset>
        <div class="field">
          <label class="check check--lg"
            ><input id="media-private" v-model="isPrivate" type="checkbox" :aria-describedby="unpublishing ? 'media-private-warning media-private-hint' : 'media-private-hint'" /> Private</label
          >
          <p v-if="unpublishing" id="media-private-warning" class="alert alert--warning" role="status" data-testid="private-warning">
            This file has been public. Making it private stops this site serving it, but copies already fetched by browsers, CDNs or
            proxies were allowed to be cached for up to a year and can't be recalled. If it must not be seen, also purge it from your CDN.
          </p>
          <p id="media-private-hint" class="field__hint">Private files aren't on the public site. Share them with a link that expires.</p>
        </div>
        <button type="submit" class="btn btn--primary">Save details</button>
      </form>
      <template v-if="selected.private">
        <button type="button" class="btn" style="margin-top: 0.75rem" @click="makeLink">Create a 1-hour link</button>
        <p v-if="signedLink" class="field__hint" style="overflow-wrap: anywhere">
          Link: <a :href="signedLink" target="_blank" rel="noopener">{{ signedLink }}</a>
        </p>
      </template>
      <p v-else class="field__hint">URL: <a :href="mediaUrl(selected)" target="_blank" rel="noopener">{{ mediaUrl(selected) }}</a></p>
    </aside>
  </div>
</template>
