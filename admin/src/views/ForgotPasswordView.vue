<script setup lang="ts">
// E02-07: ask for a reset link. The answer is the same whether or not the
// address has an account.
import { ref } from 'vue'
import { RouterLink } from 'vue-router'
import { api, ApiError } from '../api'
import AuthCard from '../components/AuthCard.vue'

const email = ref('')
const busy = ref(false)
const sent = ref('')
const error = ref('')

async function submit() {
  busy.value = true
  error.value = ''
  try {
    sent.value = (await api.requestPasswordReset(email.value.trim())).message
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not reach the server.'
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <AuthCard title="Reset your password">
    <p v-if="sent" class="alert alert--success" role="status">{{ sent }}</p>
    <form v-else novalidate @submit.prevent="submit">
      <p>Enter your account's email address and we'll send you a link to choose a new password.</p>
      <p v-if="error" id="forgot-error" class="alert alert--error" role="alert">{{ error }}</p>
      <div class="field">
        <label for="forgot-email">Email</label>
        <input id="forgot-email" v-model="email" type="email" autocomplete="username" required :aria-describedby="error ? 'forgot-error' : undefined" />
      </div>
      <button type="submit" class="btn btn--primary" :disabled="busy || !email">{{ busy ? 'Sending…' : 'Send the link' }}</button>
    </form>
    <p><RouterLink to="/login">Back to log in</RouterLink></p>
  </AuthCard>
</template>
