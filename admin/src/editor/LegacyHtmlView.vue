<script setup lang="ts">
import { computed, ref } from 'vue'
import { NodeViewWrapper, nodeViewProps } from '@tiptap/vue-3'
import { sanitizePreview } from '../sanitize'

const props = defineProps(nodeViewProps)
const editing = ref(false)
const draft = ref('')
const uid = `lh-${Math.random().toString(36).slice(2, 9)}`

const preview = computed(() => sanitizePreview(String(props.node.attrs.html ?? '')))
const label = computed(() => {
  const src = props.node.attrs.source as string | null
  return src ? `Imported HTML (${src})` : 'Custom HTML'
})

function startEdit() {
  draft.value = String(props.node.attrs.html ?? '')
  editing.value = true
}
function save() {
  props.updateAttributes({ html: draft.value })
  editing.value = false
}
</script>

<template>
  <NodeViewWrapper :class="['node-box', { 'is-selected': selected }]" data-type="legacy-html" contenteditable="false">
    <div class="node-box__head">
      <span>{{ label }}<template v-if="node.attrs.note"> · {{ node.attrs.note }}</template></span>
      <span>
        <button v-if="!editing" type="button" class="btn btn--quiet" @click="startEdit">Edit HTML</button>
        <button type="button" class="btn btn--quiet btn--danger" @click="deleteNode()">Remove</button>
      </span>
    </div>
    <div v-if="editing">
      <label :for="uid">HTML</label>
      <textarea :id="uid" v-model="draft" spellcheck="false"></textarea>
      <div class="toolbar-row" style="margin-top: 0.5rem">
        <button type="button" class="btn btn--primary" @click="save">Apply</button>
        <button type="button" class="btn" @click="editing = false">Cancel</button>
      </div>
    </div>
    <!-- eslint-disable-next-line vue/no-v-html -- sanitised with DOMPurify -->
    <div v-else class="node-box__preview" v-html="preview"></div>
  </NodeViewWrapper>
</template>
