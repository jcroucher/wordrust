<script setup lang="ts">
// E02-08: confirms the address from the emailed link. Needs a click (not an
// automatic POST on load), so link scanners in mail filters can't use it up.
import { computed, ref } from 'vue'
import { RouterLink, useRoute } from 'vue-router'
import { api, ApiError } from '../api'
import AuthCard from '../components/AuthCard.vue'

const route = useRoute()
const token = computed(() => (typeof route.query.token === 'string' ? route.query.token : ''))
const busy = ref(false)
const done = ref(false)
const error = ref('')

async function confirm() {
  busy.value = true
  error.value = ''
  try {
    await api.verifyEmail(token.value)
    done.value = true
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not reach the server.'
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <AuthCard title="Confirm your email address">
    <template v-if="done">
      <p class="alert alert--success" role="status">Thanks, your email address is confirmed.</p>
      <p><RouterLink to="/login">Log in</RouterLink></p>
    </template>
    <template v-else>
      <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
      <p v-if="!token" class="alert alert--error" role="alert">This link is incomplete. Open the link from your email again.</p>
      <button v-else type="button" class="btn btn--primary" :disabled="busy" @click="confirm">{{ busy ? 'Confirming…' : 'Confirm my email address' }}</button>
    </template>
  </AuthCard>
</template>
