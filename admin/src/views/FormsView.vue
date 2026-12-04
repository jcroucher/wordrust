<script setup lang="ts">
// Forms and what visitors sent with them (E16c-06). A page shows a form with
// the theme's Form section. Submissions are personal data: they're kept for
// the form's retention period, and can be deleted one by one.
import { computed, onMounted, ref } from 'vue'
import { api, ApiError, type FormDef, type FormInput, type FormSubmission } from '../api'
import { announce } from '../store'

const forms = ref<FormDef[]>([])
const unfiled = ref(0)
const error = ref('')
const loading = ref(false)

// The submissions shown: a form id, or 'none' for imported messages.
const selected = ref<string | null>(null)
const subs = ref<FormSubmission[]>([])
const total = ref(0)
const offset = ref(0)
const PAGE = 50

const selectedForm = computed(() => forms.value.find((f) => f.id === selected.value) ?? null)
const selectedTitle = computed(() => (selected.value === 'none' ? 'Imported messages' : (selectedForm.value?.title ?? '')))

async function load() {
  loading.value = true
  try {
    const r = await api.forms()
    forms.value = r.items
    unfiled.value = r.unfiled_submissions
    error.value = ''
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the forms.'
  } finally {
    loading.value = false
  }
}
onMounted(load)

async function show(form: string, at = 0) {
  selected.value = form
  offset.value = at
  try {
    const r = await api.formSubmissions(form, at, PAGE)
    subs.value = r.items
    total.value = r.total
    announce(`${r.total} submission${r.total === 1 ? '' : 's'} for ${selectedTitle.value}.`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the submissions.'
  }
}

/** The submission's values, in the form's field order when the form is known; a file's row links its download. */
function rows(s: FormSubmission): [string, string, string?][] {
  const order = selectedForm.value?.fields.map((f) => f.name) ?? []
  const label = (k: string) => selectedForm.value?.fields.find((f) => f.name === k)?.label || k
  const keys = [...order.filter((k) => k in s.data), ...Object.keys(s.data).filter((k) => !order.includes(k))]
  const out: [string, string, string?][] = keys.map((k) => {
    const v = s.data[k]
    return [label(k), Array.isArray(v) ? v.join(', ') : String(v ?? '')]
  })
  for (const [k, f] of Object.entries(s.files ?? {})) {
    out.push([label(k), f.name, `/api/v1/form-submissions/${encodeURIComponent(s.id)}/files/${encodeURIComponent(k)}`])
  }
  return out
}

function when(iso: string): string {
  return new Date(iso).toLocaleString()
}

async function removeSubmission(s: FormSubmission) {
  if (!window.confirm(`Delete this submission from ${when(s.created_at)}? This can't be undone.`)) return
  try {
    await api.deleteFormSubmission(s.id)
    announce('Deleted the submission.')
    await load()
    if (selected.value) await show(selected.value, offset.value)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not delete it.'
  }
}

// ---- Editing a form ---------------------------------------------------------
const editing = ref<FormDef | null>(null)
const open = ref(false)
const saving = ref(false)
const fieldErrors = ref<Record<string, string>>({})
const draft = ref({ title: '', slug: '', submit_label: 'Send', retention_days: 365, fields: '[]', mail: '[]', sent: '', invalid: '' })

function startNew() {
  editing.value = null
  draft.value = {
    title: '',
    slug: '',
    submit_label: 'Send',
    retention_days: 365,
    fields: JSON.stringify([{ name: 'your_name', type: 'text', label: 'Your name', required: true }, { name: 'your_email', type: 'email', label: 'Your email', required: true }, { name: 'message', type: 'textarea', label: 'Message' }], null, 2),
    mail: JSON.stringify([{ to: 'you@example.org', subject: 'Message from {{ fields.your_name }}', body: '{{ fields.message }}' }], null, 2),
    sent: 'Thank you. Your message was sent.',
    invalid: 'Please check the fields marked below.',
  }
  fieldErrors.value = {}
  open.value = true
}

function startEdit(f: FormDef) {
  editing.value = f
  draft.value = {
    title: f.title,
    slug: f.slug,
    submit_label: f.submit_label,
    retention_days: f.retention_days,
    fields: JSON.stringify(f.fields, null, 2),
    mail: JSON.stringify(f.mail, null, 2),
    sent: f.messages.sent,
    invalid: f.messages.invalid,
  }
  fieldErrors.value = {}
  open.value = true
}

function parse(name: 'fields' | 'mail'): unknown[] | null {
  try {
    const v = JSON.parse(draft.value[name])
    if (Array.isArray(v)) return v
  } catch {
    /* reported below */
  }
  fieldErrors.value[name] = 'This must be a JSON list.'
  return null
}

async function save() {
  fieldErrors.value = {}
  const fields = parse('fields')
  const mail = parse('mail')
  if (!fields || !mail) return
  const body: FormInput = {
    title: draft.value.title,
    slug: draft.value.slug,
    submit_label: draft.value.submit_label,
    retention_days: Number(draft.value.retention_days),
    fields: fields as FormInput['fields'],
    mail: mail as FormInput['mail'],
    messages: { sent: draft.value.sent, invalid: draft.value.invalid },
  }
  saving.value = true
  try {
    const f = editing.value ? await api.updateForm(editing.value.id, body) : await api.createForm(body)
    announce(`Saved the form ${f.title}.`)
    open.value = false
    await load()
  } catch (e) {
    if (e instanceof ApiError) {
      error.value = e.message
      if (e.status === 409) fieldErrors.value = { slug: e.message }
      announce(`Not saved: ${e.message}`)
    } else {
      error.value = 'Could not reach the server.'
    }
  } finally {
    saving.value = false
  }
}

async function removeForm(f: FormDef) {
  if (!window.confirm(`Delete the form ${f.title}? Its submissions are kept, under Imported messages.`)) return
  try {
    await api.deleteForm(f.id)
    announce(`Deleted the form ${f.title}.`)
    if (selected.value === f.id) selected.value = null
    await load()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not delete it.'
  }
}

function err(name: string): string | undefined {
  return fieldErrors.value[name] ? `fm-${name}-err` : undefined
}
</script>

<template>
  <div class="page-head">
    <h1>Forms</h1>
    <button type="button" class="btn btn--primary" @click="startNew">New form</button>
  </div>
  <p class="muted">Show a form on a page with the Form section. What visitors send is stored here and mailed as each form says. Submissions are personal data: each form deletes them after its retention period.</p>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

  <table class="list">
    <caption class="visually-hidden">Forms</caption>
    <thead>
      <tr>
        <th scope="col">Form</th>
        <th scope="col">Slug</th>
        <th scope="col">Submissions</th>
        <th scope="col"><span class="visually-hidden">Actions</span></th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="f in forms" :key="f.id">
        <td>{{ f.title }}<div v-if="f.origin" class="muted">Imported ({{ f.origin }})</div></td>
        <td><code>{{ f.slug }}</code></td>
        <td>{{ f.submissions ?? 0 }}</td>
        <td class="toolbar-row" style="margin: 0">
          <button type="button" class="btn btn--quiet" @click="show(f.id)">Submissions<span class="visually-hidden"> to {{ f.title }}</span></button>
          <button type="button" class="btn btn--quiet" @click="startEdit(f)">Edit<span class="visually-hidden"> {{ f.title }}</span></button>
          <button type="button" class="btn btn--quiet btn--danger" @click="removeForm(f)">Delete<span class="visually-hidden"> {{ f.title }}</span></button>
        </td>
      </tr>
      <tr v-if="unfiled">
        <td>Imported messages<div class="muted">Their form didn't come over</div></td>
        <td></td>
        <td>{{ unfiled }}</td>
        <td><button type="button" class="btn btn--quiet" @click="show('none')">Submissions<span class="visually-hidden"> without a form</span></button></td>
      </tr>
      <tr v-if="!loading && !forms.length && !unfiled">
        <td colspan="4" class="muted">No forms yet.</td>
      </tr>
    </tbody>
  </table>

  <section v-if="selected" class="stack" aria-labelledby="fm-subs-title">
    <h2 id="fm-subs-title">Submissions: {{ selectedTitle }}</h2>
    <p v-if="!subs.length" class="muted">None.</p>
    <article v-for="s in subs" :key="s.id" class="card stack">
      <h3 style="margin: 0">{{ when(s.created_at) }}</h3>
      <dl class="submission">
        <template v-for="[k, v, href] in rows(s)" :key="k">
          <dt>{{ k }}</dt>
          <dd v-if="href"><a :href="href" download>Download {{ v }}</a></dd>
          <dd v-else style="white-space: pre-wrap; overflow-wrap: anywhere">{{ v }}</dd>
        </template>
      </dl>
      <div class="toolbar-row" style="margin: 0">
        <button type="button" class="btn btn--quiet btn--danger" @click="removeSubmission(s)">Delete<span class="visually-hidden"> the submission from {{ when(s.created_at) }}</span></button>
      </div>
    </article>
    <nav v-if="total > PAGE" class="toolbar-row" aria-label="Submission pages">
      <button type="button" class="btn" :disabled="offset === 0" @click="show(selected!, offset - PAGE)">Newer</button>
      <span>{{ offset + 1 }}–{{ Math.min(offset + PAGE, total) }} of {{ total }}</span>
      <button type="button" class="btn" :disabled="offset + PAGE >= total" @click="show(selected!, offset + PAGE)">Older</button>
    </nav>
  </section>

  <form v-if="open" class="card stack" novalidate aria-labelledby="fm-edit-title" @submit.prevent="save">
    <h2 id="fm-edit-title" style="margin-top: 0">{{ editing ? `Edit ${editing.title}` : 'New form' }}</h2>
    <div class="field">
      <label for="fm-title">Title</label>
      <input id="fm-title" v-model="draft.title" type="text" required />
    </div>
    <div class="field">
      <label for="fm-slug">Slug</label>
      <input id="fm-slug" v-model="draft.slug" type="text" required aria-describedby="fm-slug-hint" :aria-invalid="!!fieldErrors.slug" />
      <p id="fm-slug-hint" class="field__hint">Lowercase letters, digits and dashes. The Form section names the form by it.</p>
      <p v-if="fieldErrors.slug" id="fm-slug-err" class="field__error">{{ fieldErrors.slug }}</p>
    </div>
    <div class="field">
      <label for="fm-submit">Button label</label>
      <input id="fm-submit" v-model="draft.submit_label" type="text" />
    </div>
    <div class="field">
      <label for="fm-retention">Keep submissions for (days, 0 keeps them)</label>
      <input id="fm-retention" v-model.number="draft.retention_days" type="number" min="0" max="36500" />
    </div>
    <div class="field">
      <label for="fm-fields">Fields (JSON)</label>
      <textarea id="fm-fields" v-model="draft.fields" rows="10" spellcheck="false" aria-describedby="fm-fields-hint" :aria-invalid="!!fieldErrors.fields"></textarea>
      <p id="fm-fields-hint" class="field__hint">Each field: name, type (text, email, url, tel, number, date, textarea, select, checkbox, radio, consent, file), label, required, options.</p>
      <p v-if="fieldErrors.fields" :id="err('fields')" class="field__error">{{ fieldErrors.fields }}</p>
    </div>
    <div class="field">
      <label for="fm-mail">Mail (JSON)</label>
      <textarea id="fm-mail" v-model="draft.mail" rows="8" spellcheck="false" aria-describedby="fm-mail-hint" :aria-invalid="!!fieldErrors.mail"></textarea>
      <p id="fm-mail-hint" class="field__hint">Each mail: to, subject, body, html. Write a value as {{ '{' + '{ fields.your_email }' + '}' }}; also site.title and form.title.</p>
      <p v-if="fieldErrors.mail" :id="err('mail')" class="field__error">{{ fieldErrors.mail }}</p>
    </div>
    <div class="field">
      <label for="fm-sent">Message after sending</label>
      <input id="fm-sent" v-model="draft.sent" type="text" />
    </div>
    <div class="field">
      <label for="fm-invalid">Message when a field is wrong</label>
      <input id="fm-invalid" v-model="draft.invalid" type="text" />
    </div>
    <div class="toolbar-row" style="margin: 0">
      <button type="submit" class="btn btn--primary" :disabled="saving">Save</button>
      <button type="button" class="btn" @click="open = false">Cancel</button>
    </div>
  </form>
</template>
