import { createRouter, createWebHistory, type RouteRecordRaw, type Router, type RouterHistory } from 'vue-router'
import { store, loadSession } from './store'

export const routes: RouteRecordRaw[] = [
  { path: '/login', name: 'login', component: () => import('./views/LoginView.vue'), meta: { title: 'Log in', public: true } },
  { path: '/forgot-password', name: 'forgot-password', component: () => import('./views/ForgotPasswordView.vue'), meta: { title: 'Reset your password', public: true, bare: true } },
  { path: '/reset-password', name: 'reset-password', component: () => import('./views/ResetPasswordView.vue'), meta: { title: 'Choose a password', public: true, bare: true } },
  { path: '/register', name: 'register', component: () => import('./views/RegisterView.vue'), meta: { title: 'Create an account', public: true, bare: true } },
  { path: '/verify-email', name: 'verify-email', component: () => import('./views/VerifyEmailView.vue'), meta: { title: 'Confirm your email', public: true, bare: true } },
  { path: '/install', name: 'install', component: () => import('./views/InstallView.vue'), meta: { title: 'Set up your site', public: true, bare: true } },
  { path: '/', name: 'dashboard', component: () => import('./views/DashboardView.vue'), meta: { title: 'Dashboard' } },
  { path: '/content/:type', name: 'list', component: () => import('./views/ListView.vue'), props: true, meta: { title: 'Content' } },
  { path: '/content/:type/new', name: 'new', component: () => import('./views/EditView.vue'), props: (r) => ({ type: r.params.type, id: null }), meta: { title: 'New' } },
  { path: '/content/:type/:id', name: 'edit', component: () => import('./views/EditView.vue'), props: true, meta: { title: 'Edit' } },
  { path: '/taxonomies/:taxonomy?', name: 'taxonomies', component: () => import('./views/TaxonomyView.vue'), props: true, meta: { title: 'Taxonomies' } },
  { path: '/menus', name: 'menus', component: () => import('./views/MenusView.vue'), meta: { title: 'Menus' } },
  { path: '/redirects', name: 'redirects', component: () => import('./views/RedirectsView.vue'), meta: { title: 'Redirects' } },
  { path: '/forms', name: 'forms', component: () => import('./views/FormsView.vue'), meta: { title: 'Forms' } },
  { path: '/store/orders', name: 'orders', component: () => import('./views/OrdersView.vue'), meta: { title: 'Orders' } },
  { path: '/store/orders/:id', name: 'order', component: () => import('./views/OrdersView.vue'), props: true, meta: { title: 'Orders' } },
  { path: '/store/coupons', name: 'coupons', component: () => import('./views/CouponsView.vue'), meta: { title: 'Coupons and stock' } },
  { path: '/store/settings', name: 'store-settings', component: () => import('./views/StoreSettingsView.vue'), meta: { title: 'Store settings' } },
  { path: '/plugins', name: 'plugins', component: () => import('./views/PluginsView.vue'), meta: { title: 'Plugins' } },
  { path: '/media', name: 'media', component: () => import('./views/MediaView.vue'), meta: { title: 'Media' } },
  { path: '/import', name: 'import', component: () => import('./views/ImportView.vue'), meta: { title: 'Import WordPress' } },
  { path: '/import/:runId', name: 'import-run', component: () => import('./views/ImportView.vue'), props: true, meta: { title: 'Import WordPress' } },
  { path: '/migrate', name: 'migrate', component: () => import('./views/MigrationView.vue'), meta: { title: 'Migrate from WordPress' } },
  { path: '/migrate/:id', name: 'migration', component: () => import('./views/MigrationView.vue'), props: true, meta: { title: 'Migrate from WordPress' } },
  { path: '/changes', name: 'changes', component: () => import('./views/ChangeRequestsView.vue'), meta: { title: 'AI changes' } },
  { path: '/changes/:id', name: 'change', component: () => import('./views/ChangeRequestsView.vue'), props: true, meta: { title: 'AI changes' } },
  { path: '/releases', name: 'releases', component: () => import('./views/ReleasesView.vue'), meta: { title: 'Releases' } },
  { path: '/oauth/consent', name: 'oauth-consent', component: () => import('./views/OAuthConsentView.vue'), meta: { title: 'Allow access', bare: true } },
  { path: '/tokens', name: 'tokens', component: () => import('./views/TokensView.vue'), meta: { title: 'Access tokens' } },
  { path: '/users', name: 'users', component: () => import('./views/UsersView.vue'), meta: { title: 'Users' } },
  { path: '/email', name: 'email', component: () => import('./views/EmailView.vue'), meta: { title: 'Email' } },
  { path: '/appearance', name: 'appearance', component: () => import('./views/AppearanceView.vue'), meta: { title: 'Appearance' } },
  { path: '/design', name: 'design', component: () => import('./views/DesignView.vue'), meta: { title: 'Design' } },
  { path: '/developer/health', name: 'health', component: () => import('./views/HealthView.vue'), meta: { title: 'Health' } },
  { path: '/developer/logs', name: 'logs', component: () => import('./views/LogsView.vue'), meta: { title: 'Logs' } },
  { path: '/developer/jobs', name: 'jobs', component: () => import('./views/JobsView.vue'), meta: { title: 'Jobs' } },
  { path: '/developer/contracts', name: 'contracts', component: () => import('./views/ContractsView.vue'), meta: { title: 'Contracts' } },
  { path: '/developer/performance', name: 'performance', component: () => import('./views/PerformanceView.vue'), meta: { title: 'Performance' } },
  { path: '/settings', name: 'settings', component: () => import('./views/SettingsView.vue'), meta: { title: 'Settings' } },
  { path: '/:pathMatch(.*)*', name: 'not-found', component: () => import('./views/NotFoundView.vue'), meta: { title: 'Not found', public: true } },
]

export function makeRouter(history: RouterHistory = createWebHistory('/admin/')): Router {
  const router = createRouter({ history, routes })
  router.beforeEach(async (to) => {
    if (!store.checked) await loadSession()
    if (!to.meta.public && !store.user) return { name: 'login', query: { next: to.fullPath } }
    if (to.name === 'login' && store.user) return { name: 'dashboard' }
    return true
  })
  router.afterEach((to) => {
    document.title = `${String(to.meta.title ?? 'Admin')} · wordrust`
  })
  return router
}
