<script setup lang="ts">
// E02-09: list, invite, change roles, deactivate. Role changes, admin
// invites, deactivation and reactivation need the admin's password again.
import { computed, onMounted, reactive, ref } from 'vue'
import { api, ApiError, STAFF_ROLES, type Role, type User } from '../api'
import { announce, store } from '../store'
import { useStepUp } from '../stepUp'

const users = ref<User[]>([])
const loading = ref(true)
const error = ref('')
const stepUp = useStepUp()

const invite = reactive({ email: '', display_name: '', role: 'author' as Role })
const inviteError = ref('')
const inviting = ref(false)

/** Pending role per user id, edited in the table before saving. */
const roleDraft = reactive<Record<string, Role>>({})
const rowError = ref('')
const busyId = ref<string | null>(null)

const isAdmin = computed(() => store.user?.role === 'admin')
const registration = ref(false)
const registrationError = ref('')

async function toggleRegistration() {
  registrationError.value = ''
  try {
    registration.value = (await api.setRegistration(!registration.value)).registration
    announce(registration.value ? 'Registration is on.' : 'Registration is off.')
  } catch (e) {
    registrationError.value = e instanceof ApiError ? e.message : 'Registration could not be changed.'
  }
}
/** Whether some action on this screen would need the password now. */
const showPassword = computed(() => stepUp.needsPassword.value)

function statusLabel(u: User): string {
  if (u.status === 'deactivated') return 'Deactivated'
  if (u.status === 'unverified') return 'Email not confirmed'
  return 'Active'
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    registration.value = await api
      .authOptions()
      .then((o) => o.registration)
      .catch(() => false)
    users.value = await api.users()
    for (const u of users.value) roleDraft[u.id] = u.role
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Users could not be loaded.'
  } finally {
    loading.value = false
  }
}

async function sendInvite() {
  inviting.value = true
  inviteError.value = ''
  try {
    if (invite.role === 'admin') await stepUp.ensure()
    const u = await api.inviteUser({ email: invite.email.trim(), display_name: invite.display_name.trim(), role: invite.role })
    announce(`Invitation sent to ${u.email}.`)
    invite.email = ''
    invite.display_name = ''
    await load()
  } catch (e) {
    inviteError.value = e instanceof ApiError && e.code === 'email_taken' ? 'A user with that email already exists.' : stepUp.message(e, 'The invitation could not be sent.')
  } finally {
    inviting.value = false
  }
}

async function act(u: User, action: () => Promise<User>, done: string) {
  busyId.value = u.id
  rowError.value = ''
  try {
    await stepUp.ensure()
    await action()
    announce(done)
    await load()
  } catch (e) {
    rowError.value =
      e instanceof ApiError && (e.code === 'last_admin' || e.code === 'cannot_deactivate_self') ? e.message : stepUp.message(e, 'That change could not be saved.')
    roleDraft[u.id] = u.role
  } finally {
    busyId.value = null
  }
}

function saveRole(u: User) {
  const role = roleDraft[u.id]!
  return act(u, () => api.updateUser(u.id, { role }), `${u.email} is now ${role}.`)
}

function deactivate(u: User) {
  return act(u, () => api.deactivateUser(u.id), `Deactivated ${u.email}.`)
}

function reactivate(u: User) {
  return act(u, () => api.reactivateUser(u.id), `Reactivated ${u.email}.`)
}

onMounted(() => {
  if (isAdmin.value) load()
})
</script>

<template>
  <div class="page-head">
    <h1>Users</h1>
  </div>
  <p v-if="!isAdmin" class="alert alert--error" role="alert">Only admins can manage users.</p>
  <template v-else>
    <div v-if="error" class="alert alert--error" role="alert">{{ error }}</div>

    <div v-if="showPassword" class="card field">
      <label for="users-password">Your password</label>
      <input id="users-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" aria-describedby="users-password-hint" />
      <p id="users-password-hint" class="field__hint">
        Changing a role, inviting an admin, and deactivating or reactivating an account need your password again (valid for five minutes).
      </p>
    </div>

    <p v-if="rowError" class="alert alert--error" role="alert">{{ rowError }}</p>
    <p v-if="loading" class="muted">Loading users…</p>
    <table v-else class="list">
      <thead>
        <tr>
          <th scope="col">Name</th>
          <th scope="col">Email</th>
          <th scope="col">Status</th>
          <th scope="col">Role</th>
          <th scope="col"><span class="visually-hidden">Actions</span></th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="u in users" :key="u.id">
          <td>{{ u.display_name }}</td>
          <td>{{ u.email }}</td>
          <td>{{ statusLabel(u) }}</td>
          <td>
            <label class="visually-hidden" :for="`role-${u.id}`">Role for {{ u.email }}</label>
            <select :id="`role-${u.id}`" v-model="roleDraft[u.id]" :disabled="u.status === 'deactivated'">
              <option v-if="u.role === 'subscriber'" value="subscriber">subscriber</option>
              <option v-for="r in STAFF_ROLES" :key="r" :value="r">{{ r }}</option>
            </select>
            <button
              v-if="roleDraft[u.id] !== u.role"
              type="button"
              class="btn"
              :disabled="busyId === u.id"
              :aria-label="`Save role for ${u.email}`"
              @click="saveRole(u)"
            >
              Save
            </button>
          </td>
          <td>
            <button
              v-if="u.status !== 'deactivated' && u.id !== store.user?.id"
              type="button"
              class="btn btn--danger"
              :disabled="busyId === u.id"
              :aria-label="`Deactivate ${u.email}`"
              @click="deactivate(u)"
            >
              Deactivate
            </button>
            <button
              v-else-if="u.status === 'deactivated'"
              type="button"
              class="btn"
              :disabled="busyId === u.id"
              :aria-label="`Reactivate ${u.email}`"
              @click="reactivate(u)"
            >
              Reactivate
            </button>
          </td>
        </tr>
      </tbody>
    </table>

    <section class="card stack" aria-labelledby="registration-heading">
      <h2 id="registration-heading">Registration</h2>
      <p>
        {{ registration ? 'Anyone can create a subscriber account from the log-in page. They must confirm their email address first.' : 'Only people you invite can have an account.' }}
      </p>
      <p v-if="registrationError" class="field__error" role="alert">{{ registrationError }}</p>
      <button type="button" class="btn" :aria-pressed="registration" @click="toggleRegistration">
        {{ registration ? 'Turn registration off' : 'Turn registration on' }}
      </button>
    </section>

    <section class="card stack" aria-labelledby="invite-heading">
      <h2 id="invite-heading">Invite someone</h2>
      <form @submit.prevent="sendInvite">
        <div class="field">
          <label for="invite-email">Email</label>
          <input id="invite-email" v-model="invite.email" type="email" required />
        </div>
        <div class="field">
          <label for="invite-name">Name</label>
          <input id="invite-name" v-model="invite.display_name" type="text" maxlength="200" />
        </div>
        <div class="field">
          <label for="invite-role">Role</label>
          <select id="invite-role" v-model="invite.role">
            <option v-for="r in STAFF_ROLES" :key="r" :value="r">{{ r }}</option>
          </select>
        </div>
        <p v-if="inviteError" class="field__error" role="alert">{{ inviteError }}</p>
        <button type="submit" class="btn btn--primary" :disabled="inviting || !invite.email">{{ inviting ? 'Sending…' : 'Send invitation' }}</button>
      </form>
    </section>
  </template>
</template>
