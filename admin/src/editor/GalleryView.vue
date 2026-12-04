<script setup lang="ts">
import { computed } from 'vue'
import { NodeViewWrapper, nodeViewProps } from '@tiptap/vue-3'
import type { GalleryImage } from './extensions'

const props = defineProps(nodeViewProps)
const images = computed(() => (props.node.attrs.images ?? []) as GalleryImage[])
</script>

<template>
  <NodeViewWrapper :class="['node-box', { 'is-selected': selected }]" data-type="gallery" contenteditable="false">
    <div class="node-box__head">
      <span>Gallery · {{ images.length }} image{{ images.length === 1 ? '' : 's' }}</span>
      <button type="button" class="btn btn--quiet btn--danger" @click="deleteNode()">Remove</button>
    </div>
    <div class="gallery-strip">
      <img v-for="(img, i) in images" :key="i" :src="img.src" :alt="img.alt ?? ''" />
    </div>
  </NodeViewWrapper>
</template>
