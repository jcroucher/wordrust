<script setup lang="ts">
// E02-07 / E02-09: choose a password from an emailed reset or invitation link
// (`?token=…`, plus `&invite=1` for invitations, or `&verify=1` for the link
// an unverified account gets: it confirms the address and sets the password).
import { computed, ref } from 'vue'
import { RouterLink, useRoute } from 'vue-router'
import { api, ApiError } from '../api'
import AuthCard from '../components/AuthCard.vue'

const MIN_LENGTH = 10

const route = useRoute()
const token = computed(() => (typeof route.query.token === 'string' ? route.query.token : ''))
const invite = computed(() => route.query.invite === '1')
const verify = computed(() => route.query.verify === '1')
const title = computed(() =>
  invite.value ? 'Accept your invitation' : verify.value ? 'Confirm your email and choose a password' : 'Choose a new password',
)
const password = ref('')
const confirm = ref('')
const busy = ref(false)
const done = ref(false)
const error = ref('')

const mismatch = computed(() => confirm.value !== '' && confirm.value !== password.value)

async function submit() {
  error.value = ''
  if (password.value.length < MIN_LENGTH) {
    error.value = `Use at least ${MIN_LENGTH} characters.`
    return
  }
  if (password.value !== confirm.value) {
    error.value = 'The passwords don’t match.'
    return
  }
  busy.value = true
  try {
    await api.confirmPasswordReset(token.value, password.value)
    done.value = true
  } catch (e) {
    if (e instanceof ApiError && e.fields?.password) error.value = e.fields.password
    else error.value = e instanceof ApiError ? e.message : 'Could not reach the server.'
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <AuthCard :title="title">
    <template v-if="done">
      <p class="alert alert--success" role="status">Your password is set. You’ve been signed out everywhere else.</p>
      <p><RouterLink to="/login">Log in</RouterLink></p>
    </template>
    <template v-else-if="!token">
      <p class="alert alert--error" role="alert">This link is incomplete. Open the link from your email again.</p>
      <p><RouterLink to="/forgot-password">Ask for a new link</RouterLink></p>
    </template>
    <form v-else novalidate @submit.prevent="submit">
      <p v-if="error" id="reset-error" class="alert alert--error" role="alert">{{ error }}</p>
      <div class="field">
        <label for="reset-password">New password</label>
        <input id="reset-password" v-model="password" type="password" autocomplete="new-password" required :minlength="MIN_LENGTH" aria-describedby="reset-password-hint" />
        <p id="reset-password-hint" class="field__hint">At least {{ MIN_LENGTH }} characters. A few unrelated words work well.</p>
      </div>
      <div class="field">
        <label for="reset-confirm">Repeat the password</label>
        <input id="reset-confirm" v-model="confirm" type="password" autocomplete="new-password" required :aria-invalid="mismatch || undefined" />
      </div>
      <button type="submit" class="btn btn--primary" :disabled="busy || !password || !confirm">{{ busy ? 'Saving…' : 'Set password' }}</button>
      <p v-if="!invite"><RouterLink to="/forgot-password">Ask for a new link</RouterLink></p>
    </form>
  </AuthCard>
</template>
