<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { api, ApiError, mediaUrl, type Media } from '../api'

const props = withDefaults(defineProps<{ multiple?: boolean; title?: string }>(), { multiple: false, title: 'Choose media' })
const emit = defineEmits<{ select: [items: Media[]]; close: [] }>()

const items = ref<Media[]>([])
const next = ref<string | null>(null)
const selected = ref<string[]>([])
const loading = ref(false)
const error = ref('')
const dialog = ref<HTMLElement | null>(null)
const uid = `mp-${Math.random().toString(36).slice(2, 9)}`
let previousFocus: HTMLElement | null = null

async function load(cursor: string | null = null) {
  loading.value = true
  error.value = ''
  try {
    const page = await api.listMedia(cursor)
    items.value = cursor ? [...items.value, ...page.items] : page.items
    next.value = page.next_cursor
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load media.'
  } finally {
    loading.value = false
  }
}

function toggle(m: Media) {
  if (!props.multiple) {
    selected.value = [m.id]
    return
  }
  selected.value = selected.value.includes(m.id) ? selected.value.filter((id) => id !== m.id) : [...selected.value, m.id]
}

async function upload(e: Event) {
  const input = e.target as HTMLInputElement
  const files = Array.from(input.files ?? [])
  for (const f of files) {
    try {
      const m = await api.uploadMedia(f)
      items.value = [m, ...items.value]
      toggle(m)
    } catch (err) {
      error.value = err instanceof ApiError ? `${f.name}: ${err.message}` : `${f.name}: upload failed.`
    }
  }
  input.value = ''
}

function confirm() {
  const chosen = selected.value.map((id) => items.value.find((m) => m.id === id)).filter((m): m is Media => !!m)
  emit('select', chosen)
}

function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    e.stopPropagation()
    emit('close')
  }
  if (e.key === 'Tab' && dialog.value) {
    // Keep focus inside the dialog.
    const focusables = Array.from(
      dialog.value.querySelectorAll<HTMLElement>('button:not([disabled]), input, [href], [tabindex]:not([tabindex="-1"])'),
    )
    if (!focusables.length) return
    const first = focusables[0]!
    const last = focusables[focusables.length - 1]!
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault()
      last.focus()
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault()
      first.focus()
    }
  }
}

onMounted(async () => {
  previousFocus = document.activeElement as HTMLElement | null
  await nextTick()
  dialog.value?.querySelector<HTMLElement>('h2')?.focus()
  await load()
})
onBeforeUnmount(() => previousFocus?.focus?.())
</script>

<template>
  <div class="modal-backdrop" @click.self="emit('close')">
    <div ref="dialog" class="modal" role="dialog" aria-modal="true" :aria-labelledby="uid + '-title'" @keydown="onKey">
      <div class="page-head">
        <h2 :id="uid + '-title'" tabindex="-1" style="margin: 0">{{ title }}</h2>
        <button type="button" class="btn btn--quiet" @click="emit('close')">Close</button>
      </div>
      <div class="field">
        <label :for="uid + '-upload'">Upload new</label>
        <input :id="uid + '-upload'" type="file" accept="image/*" :multiple="multiple" @change="upload" />
      </div>
      <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
      <p v-if="!loading && !items.length" class="muted">No media yet.</p>
      <ul class="media-grid">
        <li v-for="m in items" :key="m.id">
          <button type="button" :aria-pressed="selected.includes(m.id)" @click="toggle(m)" @dblclick="!multiple && confirm()">
            <img :src="mediaUrl(m)" :alt="m.alt ?? ''" loading="lazy" />
            <span class="media-name">{{ m.filename }}</span>
          </button>
        </li>
      </ul>
      <div class="toolbar-row" style="margin-top: 1rem">
        <button v-if="next" type="button" class="btn" :disabled="loading" @click="load(next)">Load more</button>
        <span style="flex: 1"></span>
        <button type="button" class="btn" @click="emit('close')">Cancel</button>
        <button type="button" class="btn btn--primary" :disabled="!selected.length" @click="confirm">
          {{ multiple ? `Insert ${selected.length || ''}` : 'Select' }}
        </button>
      </div>
    </div>
  </div>
</template>
