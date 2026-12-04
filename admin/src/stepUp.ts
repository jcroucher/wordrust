// Password step-up (E02-04) for screens with several sensitive actions: the
// view shows a password field while `needsPassword` is true and calls
// `ensure()` before the action. A fresh step-up lasts five minutes.
import { computed, ref } from 'vue'
import { api, ApiError } from './api'

export function useStepUp() {
  const password = ref('')
  const until = ref(0)
  const needsPassword = computed(() => until.value <= Date.now())

  /** Steps up if needed. Throws ApiError (`invalid_credentials`) on a wrong password. */
  async function ensure(): Promise<void> {
    if (!needsPassword.value) return
    const s = await api.stepUp(password.value)
    until.value = Date.parse(s.stepped_up_until)
    password.value = ''
  }

  /** The server says the step-up lapsed: ask for the password again. */
  function expire(): void {
    until.value = 0
  }

  /** A readable message for errors from `ensure()` or the action. */
  function message(e: unknown, fallback: string): string {
    if (e instanceof ApiError && e.code === 'step_up_required') {
      expire()
      return 'Confirm your password to continue.'
    }
    if (e instanceof ApiError && e.code === 'invalid_credentials') return 'That password isn’t right.'
    if (e instanceof ApiError && e.fields && Object.keys(e.fields).length) return Object.values(e.fields).join(' ')
    return e instanceof Error ? e.message : fallback
  }

  return { password, needsPassword, ensure, expire, message }
}
