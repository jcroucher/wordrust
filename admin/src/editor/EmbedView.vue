<script setup lang="ts">
import { NodeViewWrapper, nodeViewProps } from '@tiptap/vue-3'

const props = defineProps(nodeViewProps)
const uid = `em-${Math.random().toString(36).slice(2, 9)}`

function onInput(e: Event) {
  props.updateAttributes({ url: (e.target as HTMLInputElement).value })
}
</script>

<template>
  <NodeViewWrapper :class="['node-box', { 'is-selected': selected }]" data-type="embed" contenteditable="false">
    <div class="node-box__head">
      <span>Embed<template v-if="node.attrs.provider"> · {{ node.attrs.provider }}</template></span>
      <button type="button" class="btn btn--quiet btn--danger" @click="deleteNode()">Remove</button>
    </div>
    <label :for="uid">Embed URL</label>
    <input :id="uid" type="url" :value="node.attrs.url" placeholder="https://" @change="onInput" />
  </NodeViewWrapper>
</template>
