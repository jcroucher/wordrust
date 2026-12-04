<script setup lang="ts">
import { computed, nextTick, watch } from 'vue'
import { RouterLink, RouterView, useRoute, useRouter } from 'vue-router'
import { api } from './api'
import { contentTypes, store } from './store'

const route = useRoute()
const router = useRouter()

const showShell = computed(() => !!store.user && route.name !== 'login' && !route.meta.bare)

const nav = computed(() => {
  const items: { to: string; label: string }[] = [{ to: '/', label: 'Dashboard' }]
  for (const t of contentTypes.value) items.push({ to: `/content/${t.id}`, label: t.label.many })
  items.push({ to: '/media', label: 'Media' })
  // Shared site structure: editors and admins.
  if (store.user?.role === 'admin' || store.user?.role === 'editor') {
    items.push({ to: '/taxonomies', label: 'Taxonomies' }, { to: '/menus', label: 'Menus' }, { to: '/redirects', label: 'Redirects' }, { to: '/forms', label: 'Forms' })
    // The store (E16d): products and variants are content, above.
    items.push({ to: '/store/orders', label: 'Orders' }, { to: '/store/coupons', label: 'Coupons and stock' })
  }
  if (store.user?.role === 'admin') items.push({ to: '/store/settings', label: 'Store settings' })
  if (store.user?.role === 'admin') items.push({ to: '/appearance', label: 'Appearance' }, { to: '/design', label: 'Design' }, { to: '/plugins', label: 'Plugins' })
  items.push({ to: '/import', label: 'Import' })
  if (store.user?.role === 'admin' || store.user?.role === 'editor') items.push({ to: '/changes', label: 'AI changes' })
  if (store.user?.role === 'admin') items.push({ to: '/releases', label: 'Releases' })
  if (store.user?.role === 'admin') items.push({ to: '/users', label: 'Users' }, { to: '/email', label: 'Email' })
  // Developer (E07-10).
  if (store.user?.role === 'admin') items.push({ to: '/developer/health', label: 'Health' }, { to: '/developer/logs', label: 'Logs' }, { to: '/developer/jobs', label: 'Jobs' }, { to: '/developer/contracts', label: 'Contracts' }, { to: '/developer/performance', label: 'Performance' })
  items.push({ to: '/tokens', label: 'Access tokens' }, { to: '/settings', label: 'Settings' })
  return items
})

function isActive(to: string): boolean {
  if (to === '/') return route.path === '/'
  return route.path === to || route.path.startsWith(to + '/')
}

// Move focus to the page heading after every navigation (WCAG 2.4.3).
let first = true
watch(
  () => route.fullPath,
  async () => {
    if (first) {
      first = false
      return
    }
    await nextTick()
    const h1 = document.querySelector<HTMLElement>('main h1')
    if (h1) {
      h1.setAttribute('tabindex', '-1')
      h1.focus()
    }
  },
)

async function logout() {
  await api.logout().catch(() => undefined)
  store.user = null
  await router.push({ name: 'login' })
}
</script>

<template>
  <a class="skip-link" href="#main">Skip to content</a>
  <div :class="['layout', { 'layout--bare': !showShell }]">
    <header v-if="showShell" class="topbar">
      <span class="brand">wordrust</span>
      <span class="topbar__user">
        {{ store.user?.display_name || store.user?.email }}
        <button type="button" class="btn btn--quiet" @click="logout">Log out</button>
      </span>
    </header>
    <nav v-if="showShell" class="sidenav" aria-label="Admin">
      <ul>
        <li v-for="item in nav" :key="item.to">
          <RouterLink :to="item.to" :aria-current="isActive(item.to) ? 'page' : undefined" :class="{ active: isActive(item.to) }">
            {{ item.label }}
          </RouterLink>
        </li>
      </ul>
    </nav>
    <main id="main" class="content">
      <RouterView />
    </main>
  </div>
  <div class="visually-hidden" role="status" aria-live="polite" aria-atomic="true">{{ store.announcement }}</div>
</template>
