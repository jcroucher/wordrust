<script setup lang="ts">
import { computed } from 'vue'
import { NodeViewWrapper, nodeViewProps } from '@tiptap/vue-3'

const props = defineProps(nodeViewProps)
const uid = `mp-${Math.random().toString(36).slice(2, 9)}`
const kind = computed(() => (props.node.type.name === 'video' ? 'Video' : 'Audio'))

function onInput(e: Event) {
  props.updateAttributes({ src: (e.target as HTMLInputElement).value })
}
</script>

<template>
  <NodeViewWrapper :class="['node-box', { 'is-selected': selected }]" :data-type="node.type.name" contenteditable="false">
    <div class="node-box__head">
      <span>{{ kind }}</span>
      <button type="button" class="btn btn--quiet btn--danger" @click="deleteNode()">Remove</button>
    </div>
    <label :for="uid">{{ kind }} file URL</label>
    <input :id="uid" type="url" :value="node.attrs.src" placeholder="https://" @change="onInput" />
  </NodeViewWrapper>
</template>
