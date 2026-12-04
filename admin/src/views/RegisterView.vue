<script setup lang="ts">
// E02-08: public registration, when the site turns it on. The form carries a
// time-trap token from the server and a honeypot field people never see.
import { onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import { api, ApiError } from '../api'
import AuthCard from '../components/AuthCard.vue'

const MIN_LENGTH = 10

const available = ref<boolean | null>(null)
const formToken = ref('')
const email = ref('')
const name = ref('')
const password = ref('')
/** The honeypot: hidden from people and assistive tech; bots fill it in. */
const website = ref('')
const busy = ref(false)
const sent = ref('')
const error = ref('')

onMounted(async () => {
  try {
    formToken.value = (await api.registerForm()).form_token
    available.value = true
  } catch {
    available.value = false
  }
})

async function submit() {
  error.value = ''
  if (password.value.length < MIN_LENGTH) {
    error.value = `Use a password of at least ${MIN_LENGTH} characters.`
    return
  }
  busy.value = true
  try {
    const res = await api.register({
      email: email.value.trim(),
      password: password.value,
      display_name: name.value.trim(),
      form_token: formToken.value,
      website: website.value,
    })
    sent.value = res.message
  } catch (e) {
    if (e instanceof ApiError && e.fields) error.value = Object.values(e.fields).join(' ')
    else error.value = e instanceof ApiError ? e.message : 'Could not reach the server.'
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <AuthCard title="Create an account">
    <p v-if="available === null" class="muted">Loading…</p>
    <p v-else-if="!available">This site doesn’t take new registrations.</p>
    <p v-else-if="sent" class="alert alert--success" role="status">{{ sent }}</p>
    <form v-else novalidate @submit.prevent="submit">
      <p v-if="error" id="register-error" class="alert alert--error" role="alert">{{ error }}</p>
      <div class="field">
        <label for="register-name">Name</label>
        <input id="register-name" v-model="name" type="text" autocomplete="name" maxlength="200" />
      </div>
      <div class="field">
        <label for="register-email">Email</label>
        <input id="register-email" v-model="email" type="email" autocomplete="email" required :aria-describedby="error ? 'register-error' : undefined" />
      </div>
      <div class="field">
        <label for="register-password">Password</label>
        <input id="register-password" v-model="password" type="password" autocomplete="new-password" required :minlength="MIN_LENGTH" aria-describedby="register-password-hint" />
        <p id="register-password-hint" class="field__hint">At least {{ MIN_LENGTH }} characters.</p>
      </div>
      <div class="honeypot" aria-hidden="true">
        <label for="register-website">Website</label>
        <input id="register-website" v-model="website" type="text" name="website" tabindex="-1" autocomplete="off" />
      </div>
      <button type="submit" class="btn btn--primary" :disabled="busy || !email || !password">{{ busy ? 'Creating…' : 'Create account' }}</button>
    </form>
    <p><RouterLink to="/login">Already have an account? Log in</RouterLink></p>
  </AuthCard>
</template>

<style scoped>
.honeypot {
  position: absolute;
  left: -10000px;
  width: 1px;
  height: 1px;
  overflow: hidden;
}
</style>
