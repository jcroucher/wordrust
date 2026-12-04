<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import { api, type Page, type ObjectSummary } from '../api'
import { contentTypes, store } from '../store'
import UpdateNotice from '../components/UpdateNotice.vue'

interface Count {
  id: string
  label: string
  published: number | null
  drafts: number | null
}

const counts = ref<Count[]>([])

/** Lists carry `total`; fall back to the page length for servers that omit it. */
function total(p: Page<ObjectSummary>): number {
  return p.total ?? p.items.length
}

onMounted(async () => {
  counts.value = await Promise.all(
    contentTypes.value.map(async (t) => {
      try {
        const [pub, draft] = await Promise.all([
          api.listObjects(t.id, { status: 'published', limit: 1 }),
          api.listObjects(t.id, { status: 'draft', limit: 1 }),
        ])
        return { id: t.id, label: t.label.many, published: total(pub), drafts: total(draft) }
      } catch {
        return { id: t.id, label: t.label.many, published: null, drafts: null }
      }
    }),
  )
})
</script>

<template>
  <h1>Dashboard</h1>
  <p class="muted">Welcome back{{ store.user?.display_name ? `, ${store.user.display_name}` : '' }}.</p>
  <UpdateNotice />
  <h2>Content</h2>
  <dl class="counts">
    <div v-for="c in counts" :key="c.id">
      <dt>{{ c.label }}</dt>
      <dd>
        <RouterLink :to="`/content/${c.id}`">{{ c.published ?? '–' }}</RouterLink>
      </dd>
      <span class="counts__sub">published · {{ c.drafts ?? '–' }} {{ c.drafts === 1 ? 'draft' : 'drafts' }}</span>
    </div>
  </dl>
  <h2>Moving from WordPress?</h2>
  <div class="card">
    <p style="margin-top: 0">Import posts, pages, media, categories and tags from a WordPress export file (Tools → Export in WordPress).</p>
    <RouterLink to="/import" class="btn btn--primary">Import from WordPress</RouterLink>
  </div>
</template>
