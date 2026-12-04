<script setup lang="ts">
import { NodeViewWrapper, nodeViewProps } from '@tiptap/vue-3'

const props = defineProps(nodeViewProps)
const uid = `im-${Math.random().toString(36).slice(2, 9)}`

function set(name: 'alt' | 'caption', e: Event) {
  const v = (e.target as HTMLInputElement).value
  props.updateAttributes({ [name]: v === '' ? null : v })
}
</script>

<template>
  <NodeViewWrapper as="figure" :class="['node-box', { 'is-selected': selected }]" data-type="image" contenteditable="false">
    <img :src="node.attrs.src" :alt="node.attrs.alt ?? ''" :width="node.attrs.width ?? undefined" :height="node.attrs.height ?? undefined" />
    <p v-if="!(node.attrs.alt ?? '').trim()" :id="uid + '-warn'" class="alert alert--warning alt-warning" data-testid="alt-warning">
      No alt text. Select the image and describe it, unless it's decorative.
    </p>
    <div v-if="selected" class="stack" style="margin-top: 0.5rem">
      <div class="field">
        <label :for="uid + '-alt'">Alt text</label>
        <input
          :id="uid + '-alt'"
          type="text"
          :value="node.attrs.alt ?? ''"
          :aria-describedby="(node.attrs.alt ?? '').trim() ? undefined : uid + '-warn'"
          @change="set('alt', $event)"
        />
      </div>
      <div class="field">
        <label :for="uid + '-cap'">Caption</label>
        <input :id="uid + '-cap'" type="text" :value="node.attrs.caption ?? ''" @change="set('caption', $event)" />
      </div>
    </div>
    <figcaption v-else-if="node.attrs.caption" class="muted">{{ node.attrs.caption }}</figcaption>
  </NodeViewWrapper>
</template>
