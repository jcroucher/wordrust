<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { EditorContent, useEditor } from '@tiptap/vue-3'
import type { JSONContent } from '@tiptap/core'
import { buildExtensions, toDoc } from './extensions'
import LegacyHtmlView from './LegacyHtmlView.vue'
import EmbedView from './EmbedView.vue'
import MediaPlayerView from './MediaPlayerView.vue'
import GalleryView from './GalleryView.vue'
import ImageView from './ImageView.vue'
import MediaPicker from '../components/MediaPicker.vue'
import { mediaUrl, type Media } from '../api'

const props = defineProps<{ modelValue: unknown; label?: string; id?: string }>()
const emit = defineEmits<{ 'update:modelValue': [doc: JSONContent] }>()

const labelId = `${props.id ?? 'rte'}-label`

const editor = useEditor({
  extensions: buildExtensions({ legacyHtml: LegacyHtmlView, embed: EmbedView, gallery: GalleryView, image: ImageView, audio: MediaPlayerView, video: MediaPlayerView }),
  content: toDoc(props.modelValue),
  editorProps: {
    attributes: {
      role: 'textbox',
      'aria-multiline': 'true',
      'aria-labelledby': labelId,
    },
  },
  onUpdate: ({ editor }) => emit('update:modelValue', editor.getJSON()),
})

// Replace content when the bound value changes from outside (e.g. after load).
watch(
  () => props.modelValue,
  (value) => {
    const ed = editor.value
    if (!ed) return
    const next = toDoc(value)
    if (JSON.stringify(next) !== JSON.stringify(ed.getJSON())) ed.commands.setContent(next, { emitUpdate: false })
  },
)

onBeforeUnmount(() => editor.value?.destroy())

type Popover = null | 'link' | 'embed'
const popover = ref<Popover>(null)
const popoverValue = ref('')
const popoverInput = ref<HTMLInputElement | null>(null)
const picker = ref<null | 'image' | 'gallery'>(null)

async function openPopover(kind: 'link' | 'embed') {
  popover.value = kind
  popoverValue.value = kind === 'link' ? String(editor.value?.getAttributes('link').href ?? '') : ''
  await nextTick()
  popoverInput.value?.focus()
}

function closePopover() {
  popover.value = null
  editor.value?.commands.focus()
}

function applyPopover() {
  const ed = editor.value
  if (!ed) return
  const url = popoverValue.value.trim()
  if (popover.value === 'link') {
    if (url) ed.chain().focus().extendMarkRange('link').setLink({ href: url }).run()
    else ed.chain().focus().extendMarkRange('link').unsetLink().run()
  } else if (popover.value === 'embed' && url) {
    ed.chain().focus().insertEmbed({ url }).run()
  }
  popover.value = null
}

function onPick(items: Media[]) {
  const ed = editor.value
  const kind = picker.value
  picker.value = null
  if (!ed || !items.length) return
  if (kind === 'image') {
    const m = items[0]!
    ed.chain()
      .focus()
      .setImage({ src: mediaUrl(m), alt: m.alt ?? '', title: m.title ?? undefined, width: m.width ?? undefined, height: m.height ?? undefined })
      .updateAttributes('image', { mediaId: m.id, caption: m.caption ?? null })
      .run()
  } else {
    ed.chain()
      .focus()
      .insertGallery({ images: items.map((m) => ({ src: mediaUrl(m), alt: m.alt ?? null, mediaId: m.id })) })
      .run()
  }
}

interface Btn {
  key: string
  label: string
  title: string
  run: () => void
  active?: () => boolean
  toggle?: boolean
}

const groups = computed<Btn[][]>(() => {
  const ed = editor.value
  const c = () => ed!.chain().focus()
  if (!ed) return []
  return [
    [
      { key: 'p', label: '¶', title: 'Paragraph', run: () => c().setParagraph().run(), active: () => ed.isActive('paragraph'), toggle: true },
      { key: 'h2', label: 'H2', title: 'Heading 2', run: () => c().toggleHeading({ level: 2 }).run(), active: () => ed.isActive('heading', { level: 2 }), toggle: true },
      { key: 'h3', label: 'H3', title: 'Heading 3', run: () => c().toggleHeading({ level: 3 }).run(), active: () => ed.isActive('heading', { level: 3 }), toggle: true },
      { key: 'h4', label: 'H4', title: 'Heading 4', run: () => c().toggleHeading({ level: 4 }).run(), active: () => ed.isActive('heading', { level: 4 }), toggle: true },
    ],
    [
      { key: 'bold', label: 'B', title: 'Bold', run: () => c().toggleBold().run(), active: () => ed.isActive('bold'), toggle: true },
      { key: 'italic', label: 'I', title: 'Italic', run: () => c().toggleItalic().run(), active: () => ed.isActive('italic'), toggle: true },
      { key: 'underline', label: 'U', title: 'Underline', run: () => c().toggleUnderline().run(), active: () => ed.isActive('underline'), toggle: true },
      { key: 'strike', label: 'S', title: 'Strikethrough', run: () => c().toggleStrike().run(), active: () => ed.isActive('strike'), toggle: true },
      { key: 'code', label: '</>', title: 'Inline code', run: () => c().toggleCode().run(), active: () => ed.isActive('code'), toggle: true },
      { key: 'link', label: 'Link', title: 'Link', run: () => openPopover('link'), active: () => ed.isActive('link'), toggle: true },
    ],
    [
      { key: 'ul', label: '• List', title: 'Bulleted list', run: () => c().toggleBulletList().run(), active: () => ed.isActive('bulletList'), toggle: true },
      { key: 'ol', label: '1. List', title: 'Numbered list', run: () => c().toggleOrderedList().run(), active: () => ed.isActive('orderedList'), toggle: true },
      { key: 'quote', label: '“ ”', title: 'Quote', run: () => c().toggleBlockquote().run(), active: () => ed.isActive('blockquote'), toggle: true },
      { key: 'pre', label: 'Code block', title: 'Code block', run: () => c().toggleCodeBlock().run(), active: () => ed.isActive('codeBlock'), toggle: true },
      { key: 'hr', label: '―', title: 'Horizontal rule', run: () => c().setHorizontalRule().run() },
    ],
    [
      { key: 'image', label: 'Image', title: 'Insert image', run: () => (picker.value = 'image') },
      { key: 'gallery', label: 'Gallery', title: 'Insert gallery', run: () => (picker.value = 'gallery') },
      { key: 'embed', label: 'Embed', title: 'Insert embed', run: () => openPopover('embed') },
      { key: 'html', label: 'HTML', title: 'Insert custom HTML', run: () => c().insertLegacyHtml({ html: '<p></p>', source: null }).run() },
    ],
    [
      { key: 'undo', label: 'Undo', title: 'Undo', run: () => c().undo().run() },
      { key: 'redo', label: 'Redo', title: 'Redo', run: () => c().redo().run() },
    ],
  ]
})

// Roving tabindex across all toolbar buttons (WAI-ARIA toolbar pattern).
const focusIndex = ref(0)
const toolbar = ref<HTMLElement | null>(null)
function onToolbarKey(e: KeyboardEvent) {
  const buttons = Array.from(toolbar.value?.querySelectorAll<HTMLButtonElement>('button') ?? [])
  if (!buttons.length) return
  let i = buttons.indexOf(document.activeElement as HTMLButtonElement)
  if (i < 0) i = focusIndex.value
  if (e.key === 'ArrowRight') i = (i + 1) % buttons.length
  else if (e.key === 'ArrowLeft') i = (i - 1 + buttons.length) % buttons.length
  else if (e.key === 'Home') i = 0
  else if (e.key === 'End') i = buttons.length - 1
  else return
  e.preventDefault()
  focusIndex.value = i
  buttons[i]!.focus()
}
function flatIndex(g: number, b: number): number {
  let n = 0
  for (let k = 0; k < g; k++) n += groups.value[k]!.length
  return n + b
}

// Re-render active states on selection changes.
const tick = ref(0)
watch(editor, (ed) => {
  ed?.on('selectionUpdate', () => tick.value++)
  ed?.on('transaction', () => tick.value++)
})
function pressed(btn: Btn): boolean | undefined {
  void tick.value
  return btn.toggle ? !!btn.active?.() : undefined
}

defineExpose({ editor })
</script>

<template>
  <div class="field">
    <span :id="labelId" class="label" style="display: block; font-weight: 600; margin-bottom: 0.25rem">{{ label ?? 'Content' }}</span>
    <div class="editor">
      <div ref="toolbar" class="editor-toolbar" role="toolbar" :aria-labelledby="labelId" @keydown="onToolbarKey">
        <template v-for="(group, g) in groups" :key="g">
          <span v-if="g > 0" class="sep" aria-hidden="true"></span>
          <button
            v-for="(btn, b) in group"
            :key="btn.key"
            type="button"
            :title="btn.title"
            :aria-label="btn.title"
            :aria-pressed="pressed(btn)"
            :tabindex="flatIndex(g, b) === focusIndex ? 0 : -1"
            :data-key="btn.key"
            @mousedown.prevent
            @click="btn.run()"
            @focus="focusIndex = flatIndex(g, b)"
          >
            {{ btn.label }}
          </button>
        </template>
      </div>
      <!-- Not a <form>: the editor sits inside the item's edit form, and a
           nested form's submit would also save the item. Enter applies. -->
      <div
        v-if="popover"
        class="editor-popover"
        role="group"
        :aria-label="popover === 'link' ? 'Link' : 'Embed'"
        @keydown.esc.prevent="closePopover"
      >
        <div class="field">
          <label :for="labelId + '-pop'">{{ popover === 'link' ? 'Link URL (empty removes the link)' : 'Embed URL' }}</label>
          <input :id="labelId + '-pop'" ref="popoverInput" v-model="popoverValue" type="url" placeholder="https://" @keydown.enter.prevent.stop="applyPopover" @input.stop @change.stop />
        </div>
        <button type="button" class="btn btn--primary" @click="applyPopover">Apply</button>
        <button type="button" class="btn" @click="closePopover">Cancel</button>
      </div>
      <EditorContent :editor="editor" class="editor-content" />
    </div>
    <MediaPicker
      v-if="picker"
      :multiple="picker === 'gallery'"
      :title="picker === 'gallery' ? 'Choose gallery images' : 'Choose an image'"
      @select="onPick"
      @close="picker = null"
    />
  </div>
</template>
