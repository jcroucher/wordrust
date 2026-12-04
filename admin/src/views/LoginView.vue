<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import { api, ApiError } from '../api'
import { siteApi } from '../siteApi'
import { loadTypes, store } from '../store'

const route = useRoute()
const router = useRouter()
const email = ref('')
const password = ref('')
const error = ref('')
const busy = ref(false)
const registration = ref(false)

onMounted(async () => {
  // A fresh install has no accounts yet: send the visitor to the wizard (E07-09).
  const install = await siteApi.installInfo().catch(() => null)
  if (install?.status === 'fresh') {
    await router.replace({ name: 'install' })
    return
  }
  registration.value = await api
    .authOptions()
    .then((o) => o.registration)
    .catch(() => false)
})

async function submit() {
  error.value = ''
  busy.value = true
  try {
    const s = await api.login(email.value.trim(), password.value)
    store.user = s.user
    store.checked = true
    await loadTypes()
    const next = typeof route.query.next === 'string' && route.query.next.startsWith('/') ? route.query.next : '/'
    await router.replace(next)
  } catch (e) {
    error.value =
      e instanceof ApiError && e.isUnauthorized ? 'Wrong email or password.' : e instanceof ApiError ? e.message : 'Could not reach the server.'
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="login">
    <form class="card login__card" novalidate @submit.prevent="submit">
      <h1>Log in</h1>
      <p v-if="error" id="login-error" class="alert alert--error" role="alert">{{ error }}</p>
      <div class="field">
        <label for="login-email">Email</label>
        <input id="login-email" v-model="email" type="email" autocomplete="username" required :aria-describedby="error ? 'login-error' : undefined" />
      </div>
      <div class="field">
        <label for="login-password">Password</label>
        <input id="login-password" v-model="password" type="password" autocomplete="current-password" required />
      </div>
      <button type="submit" class="btn btn--primary" :disabled="busy || !email || !password">{{ busy ? 'Logging in…' : 'Log in' }}</button>
      <p class="login__links">
        <RouterLink to="/forgot-password">Forgot your password?</RouterLink>
        <RouterLink v-if="registration" to="/register">Create an account</RouterLink>
      </p>
    </form>
  </div>
</template>

<style scoped>
.login {
  min-height: 100vh;
  display: grid;
  place-items: center;
  padding: 1rem;
}
.login__card {
  width: min(380px, 100%);
}
.login__links {
  display: flex;
  flex-wrap: wrap;
  gap: 1rem;
  margin-top: 1rem;
}
</style>
