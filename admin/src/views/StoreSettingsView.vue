<script setup lang="ts">
// Store settings (E16d): the store itself, payments, tax rates and shipping
// zones. Admins only. Payment keys need the password again, are stored
// sealed, and are never shown back: only whether they're set.
import { computed, onMounted, ref } from 'vue'
import { api, ApiError, money, type PaymentSettings, type ShippingZone, type StoreSettings, type TaxRate, type TaxRateInput, type WooImport } from '../api'
import { announce } from '../store'
import { useStepUp } from '../stepUp'

const settings = ref<StoreSettings | null>(null)
const payments = ref<PaymentSettings | null>(null)
const rates = ref<TaxRate[]>([])
const zones = ref<ShippingZone[]>([])
const error = ref('')
const notice = ref('')
const fieldErrors = ref<Record<string, string>>({})

function fail(e: unknown, fallback: string) {
  if (e instanceof ApiError) {
    fieldErrors.value = e.fields ?? {}
    error.value = e.fields && Object.keys(e.fields).length ? Object.values(e.fields).join(' ') : e.message
  } else {
    error.value = fallback
  }
  announce(`Not saved: ${error.value}`)
}

async function load() {
  try {
    ;[settings.value, payments.value, rates.value, zones.value] = await Promise.all([api.storeSettings(), api.paymentSettings(), api.taxRates(), api.shippingZones()])
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the store settings.'
  }
}
onMounted(load)

function done(what: string) {
  error.value = ''
  fieldErrors.value = {}
  notice.value = what
  announce(what)
}

async function saveSettings() {
  try {
    settings.value = await api.saveStoreSettings({ ...settings.value!, notify_email: settings.value!.notify_email || null })
    done('Saved the store settings.')
  } catch (e) {
    fail(e, 'Could not save the settings.')
  }
}

// ---- Payments -------------------------------------------------------------
const stepUp = useStepUp()
const secretKey = ref('')
const webhookSecret = ref('')
async function savePayments() {
  const body: { secret_key?: string; webhook_secret?: string } = {}
  if (secretKey.value.trim()) body.secret_key = secretKey.value.trim()
  if (webhookSecret.value.trim()) body.webhook_secret = webhookSecret.value.trim()
  try {
    await stepUp.ensure()
    payments.value = await api.savePaymentSettings(body)
    secretKey.value = ''
    webhookSecret.value = ''
    done('Saved the payment settings.')
  } catch (e) {
    error.value = stepUp.message(e, 'Could not save the payment settings.')
    announce(error.value)
  }
}

// ---- Tax rates ----------------------------------------------------------------
const blankRate = (): TaxRateInput => ({ country: '', state: '', rate: '', name: '', priority: 1, compound: false, shipping: true, class: '', position: 0 })
const rateDraft = ref<TaxRateInput | null>(null)
const rateId = ref<number | null>(null)
function editRate(r: TaxRate | null) {
  rateId.value = r?.id ?? null
  rateDraft.value = r ? { ...r } : blankRate()
}
async function saveRate() {
  try {
    await api.saveTaxRate(rateId.value, { ...rateDraft.value!, country: rateDraft.value!.country.trim().toUpperCase() })
    rateDraft.value = null
    rates.value = await api.taxRates()
    done('Saved the tax rate.')
  } catch (e) {
    fail(e, 'Could not save the tax rate.')
  }
}
async function removeRate(r: TaxRate) {
  if (!window.confirm(`Delete the tax rate ${r.name}? Orders already placed keep their tax.`)) return
  try {
    await api.deleteTaxRate(r.id)
    rates.value = await api.taxRates()
    done(`Deleted ${r.name}.`)
  } catch (e) {
    fail(e, 'Could not delete it.')
  }
}

// ---- Shipping zones -----------------------------------------------------------------
interface ZoneDraft {
  name: string
  position: number
  /** One per line: AU, US:CA, 40*, 4000...4099. */
  locations: string
  methods: { id: string; title: string; kind: 'flat' | 'free'; cost: string; taxable: boolean; requires: string; min_amount: string }[]
}
const zoneDraft = ref<ZoneDraft | null>(null)
const zoneId = ref<number | null>(null)
const dec = () => settings.value?.decimals ?? 2

function editZone(z: ShippingZone | null) {
  zoneId.value = z?.id ?? null
  zoneDraft.value = z
    ? {
        name: z.name,
        position: z.position,
        locations: z.locations.map(([c]) => c).join('\n'),
        methods: z.methods.map((m) => ({
          id: m.id,
          title: m.title,
          kind: m.kind.kind,
          cost: m.kind.kind === 'flat' ? money(m.kind.cost, dec()) : '',
          taxable: m.kind.kind === 'flat' ? m.kind.taxable : true,
          requires: m.kind.kind === 'free' ? m.kind.requires : 'nothing',
          min_amount: m.kind.kind === 'free' ? money(m.kind.min_amount, dec()) : '',
        })),
      }
    : { name: '', position: zones.value.length + 1, locations: '', methods: [{ id: '', title: 'Flat rate', kind: 'flat', cost: '', taxable: true, requires: 'nothing', min_amount: '' }] }
}

/** "AU" is a country, "US:CA" a state, anything else a postcode pattern. */
function locationsOf(text: string): { code: string; type: string }[] {
  return text
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean)
    .map((code) => ({ code, type: /^[A-Za-z]{2}$/.test(code) ? 'country' : /^[A-Za-z]{2}:.+$/.test(code) ? 'state' : 'postcode' }))
}

async function saveZone() {
  const d = zoneDraft.value!
  try {
    await api.saveShippingZone(zoneId.value, {
      name: d.name,
      position: Number(d.position),
      locations: locationsOf(d.locations),
      methods: d.methods.map((m) =>
        m.kind === 'flat'
          ? { id: m.id || undefined, title: m.title, kind: 'flat', cost: m.cost || '0', taxable: m.taxable }
          : { id: m.id || undefined, title: m.title, kind: 'free', requires: m.requires, min_amount: m.min_amount || '0' },
      ),
    })
    zoneDraft.value = null
    zones.value = await api.shippingZones()
    done('Saved the shipping zone.')
  } catch (e) {
    fail(e, 'Could not save the zone.')
  }
}
async function removeZone(z: ShippingZone) {
  if (!window.confirm(`Delete the shipping zone ${z.name}?`)) return
  try {
    await api.deleteShippingZone(z.id)
    zones.value = await api.shippingZones()
    done(`Deleted ${z.name}.`)
  } catch (e) {
    fail(e, 'Could not delete it.')
  }
}
// ---- WooCommerce import --------------------------------------------------------
const dump = ref<File | null>(null)
const found = ref<WooImport | null>(null)
const imported = ref<WooImport | null>(null)
const importing = ref(false)
function pick(e: Event) {
  dump.value = (e.target as HTMLInputElement).files?.[0] ?? null
  found.value = null
  imported.value = null
}
async function runImport(dryRun: boolean) {
  if (!dump.value) return
  importing.value = true
  error.value = ''
  try {
    const r = await api.importWooCommerce(dump.value, dryRun)
    if (dryRun) {
      found.value = r
      announce(`Found ${r.products} products and ${r.orders} orders (${r.storage === 'hpos' ? 'HPOS' : 'legacy'} order storage).`)
    } else {
      imported.value = r
      found.value = null
      ;[settings.value, rates.value, zones.value] = await Promise.all([api.storeSettings(), api.taxRates(), api.shippingZones()])
      done(`Imported ${r.products} products, ${r.variants} variants and ${r.orders} orders.`)
    }
  } catch (e) {
    fail(e, 'The import failed.')
  } finally {
    importing.value = false
  }
}
const reportedItems = computed(() => (found.value ?? imported.value)?.items.filter((i) => i.status === 'reported') ?? [])

function describe(z: ShippingZone): string {
  return z.methods
    .map((m) => (m.kind.kind === 'flat' ? `${m.title} ${money(m.kind.cost, dec())}` : `${m.title}${m.kind.requires === 'min_amount' || m.kind.requires === 'either' ? ` over ${money(m.kind.min_amount, dec())}` : ''}${m.kind.requires === 'coupon' ? ' with a coupon' : ''}`))
    .join(', ')
}
</script>

<template>
  <div class="page-head">
    <h1>Store settings</h1>
  </div>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
  <p v-else-if="notice" class="alert" role="status">{{ notice }}</p>

  <form v-if="settings" class="card stack" aria-labelledby="st-store" @submit.prevent="saveSettings">
    <h2 id="st-store" style="margin: 0">The store</h2>
    <div class="field field--check">
      <input id="st-enabled" v-model="settings.enabled" type="checkbox" />
      <label for="st-enabled">Open: shoppers can buy</label>
    </div>
    <div class="field">
      <label for="st-currency">Currency</label>
      <input id="st-currency" v-model="settings.currency" type="text" maxlength="3" required aria-describedby="st-currency-hint" :aria-invalid="!!fieldErrors.currency" />
      <p id="st-currency-hint" class="field__hint">Three letters, like AUD. It can't change once there are orders.</p>
    </div>
    <div class="field">
      <label for="st-decimals">Decimals</label>
      <input id="st-decimals" v-model.number="settings.decimals" type="number" min="0" max="4" required />
    </div>
    <div class="field">
      <label for="st-notify">Email new orders to</label>
      <input id="st-notify" v-model="settings.notify_email" type="email" autocomplete="email" :aria-invalid="!!fieldErrors.notify_email" />
    </div>
    <div class="toolbar-row" style="margin: 0"><button type="submit" class="btn btn--primary">Save</button></div>
  </form>

  <form v-if="payments" class="card stack" aria-labelledby="st-pay" @submit.prevent="savePayments">
    <h2 id="st-pay" style="margin: 0">Payments (Stripe)</h2>
    <p class="muted" style="margin: 0">Shoppers pay on Stripe's hosted page, so card details never reach this site. Whether your store qualifies for PCI SAQ A is for you to confirm with your acquirer.</p>
    <div class="field">
      <label for="st-sk">Secret key</label>
      <input id="st-sk" v-model="secretKey" type="password" autocomplete="off" aria-describedby="st-sk-hint" />
      <p id="st-sk-hint" class="field__hint">{{ payments.secret_key_set ? 'Set. Enter a new one to replace it.' : 'Not set: checkout can’t take payment yet.' }} Starts with sk_ (or rk_ for a restricted key).</p>
    </div>
    <div class="field">
      <label for="st-wh">Webhook signing secret</label>
      <input id="st-wh" v-model="webhookSecret" type="password" autocomplete="off" aria-describedby="st-wh-hint" />
      <p id="st-wh-hint" class="field__hint">{{ payments.webhook_secret_set ? 'Set.' : 'Not set.' }} In Stripe, add an endpoint for <code>{{ payments.webhook_url }}</code> with the events {{ payments.events.join(', ') }}, then paste its whsec_ secret here.</p>
    </div>
    <div v-if="stepUp.needsPassword.value" class="field">
      <label for="st-password">Your password</label>
      <input id="st-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" required />
    </div>
    <div class="toolbar-row" style="margin: 0"><button type="submit" class="btn btn--primary">Save payment settings</button></div>
  </form>

  <section class="card stack" aria-labelledby="st-woo">
    <h2 id="st-woo" style="margin: 0">Import from WooCommerce</h2>
    <p class="muted" style="margin: 0">From your WordPress site's database dump (mysqldump). Products, variations, stock, coupons, tax, shipping, customers and order history come over; orders as recorded, from HPOS or the older post storage. Importing the same dump again changes nothing.</p>
    <div class="field">
      <label for="st-dump">Database dump (.sql)</label>
      <input id="st-dump" type="file" accept=".sql,application/sql,text/plain" @change="pick" />
    </div>
    <div class="toolbar-row" style="margin: 0">
      <button type="button" class="btn" :disabled="!dump || importing" @click="runImport(true)">Check the dump</button>
      <button v-if="found" type="button" class="btn btn--primary" :disabled="importing" @click="runImport(false)">Import</button>
    </div>
    <div v-if="found || imported" role="status">
      <p v-if="found">Found {{ found.products }} products ({{ found.variants }} variants), {{ found.orders }} orders from {{ found.storage === 'hpos' ? 'HPOS' : 'legacy post' }} storage, {{ found.customers }} customers, {{ found.coupons }} coupons, {{ found.tax_rates }} tax rates and {{ found.zones }} shipping zones.</p>
      <p v-if="imported">Imported {{ imported.products }} products ({{ imported.variants }} variants), {{ imported.orders }} orders and {{ imported.customers }} customers; {{ imported.unchanged }} already here.</p>
    </div>
    <details v-if="reportedItems.length">
      <summary>{{ reportedItems.length }} not imported as they were</summary>
      <ul>
        <li v-for="(i, n) in reportedItems" :key="n">{{ i.source }}: {{ i.detail }}</li>
      </ul>
    </details>
  </section>

  <section class="card stack" aria-labelledby="st-tax">
    <h2 id="st-tax" style="margin: 0">Tax rates</h2>
    <p class="muted" style="margin: 0">Rates of the same priority don't stack; a compound rate applies on top of the others. Imported WooCommerce rates work the same way.</p>
    <table class="list">
      <caption class="visually-hidden">Tax rates</caption>
      <thead><tr><th scope="col">Name</th><th scope="col">Where</th><th scope="col">Rate</th><th scope="col">Class</th><th scope="col">Priority</th><th scope="col"><span class="visually-hidden">Actions</span></th></tr></thead>
      <tbody>
        <tr v-for="r in rates" :key="r.id">
          <td>{{ r.name }}<span v-if="r.compound" class="muted"> (compound)</span><span v-if="!r.shipping" class="muted"> (not on shipping)</span></td>
          <td>{{ r.country || 'Anywhere' }}{{ r.state ? `:${r.state}` : '' }}</td>
          <td>{{ Number(r.rate) }}%</td>
          <td>{{ r.class || 'Standard' }}</td>
          <td>{{ r.priority }}</td>
          <td class="toolbar-row" style="margin: 0">
            <button type="button" class="btn btn--quiet" @click="editRate(r)">Edit<span class="visually-hidden"> {{ r.name }}</span></button>
            <button type="button" class="btn btn--quiet btn--danger" @click="removeRate(r)">Delete<span class="visually-hidden"> {{ r.name }}</span></button>
          </td>
        </tr>
        <tr v-if="!rates.length"><td colspan="6" class="muted">No tax rates: nothing is taxed.</td></tr>
      </tbody>
    </table>
    <button v-if="!rateDraft" type="button" class="btn" @click="editRate(null)">Add a tax rate</button>
    <form v-else class="stack" aria-label="Tax rate" @submit.prevent="saveRate">
      <div class="field"><label for="tr-name">Name</label><input id="tr-name" v-model="rateDraft.name" type="text" required maxlength="100" /></div>
      <div class="field"><label for="tr-rate">Rate (%)</label><input id="tr-rate" v-model="rateDraft.rate" type="text" inputmode="decimal" required /></div>
      <div class="field"><label for="tr-country">Country (two letters; empty for anywhere)</label><input id="tr-country" v-model="rateDraft.country" type="text" maxlength="2" /></div>
      <div class="field"><label for="tr-state">State (empty for the whole country)</label><input id="tr-state" v-model="rateDraft.state" type="text" maxlength="50" /></div>
      <div class="field"><label for="tr-class">Tax class (empty for standard)</label><input id="tr-class" v-model="rateDraft.class" type="text" maxlength="100" /></div>
      <div class="field"><label for="tr-priority">Priority</label><input id="tr-priority" v-model.number="rateDraft.priority" type="number" min="1" /></div>
      <div class="field field--check"><input id="tr-compound" v-model="rateDraft.compound" type="checkbox" /><label for="tr-compound">Compound</label></div>
      <div class="field field--check"><input id="tr-shipping" v-model="rateDraft.shipping" type="checkbox" /><label for="tr-shipping">Also on shipping</label></div>
      <div class="toolbar-row" style="margin: 0">
        <button type="submit" class="btn btn--primary">Save rate</button>
        <button type="button" class="btn" @click="rateDraft = null">Cancel</button>
      </div>
    </form>
  </section>

  <section class="card stack" aria-labelledby="st-zones">
    <h2 id="st-zones" style="margin: 0">Shipping zones</h2>
    <p class="muted" style="margin: 0">The first zone that matches the address is used. A zone with no locations matches everywhere, so put it last.</p>
    <table class="list">
      <caption class="visually-hidden">Shipping zones, in order</caption>
      <thead><tr><th scope="col">Zone</th><th scope="col">Where</th><th scope="col">Methods</th><th scope="col"><span class="visually-hidden">Actions</span></th></tr></thead>
      <tbody>
        <tr v-for="z in zones" :key="z.id">
          <td>{{ z.name }}</td>
          <td>{{ z.locations.length ? z.locations.map(([c]) => c).join(', ') : 'Everywhere else' }}</td>
          <td>{{ describe(z) }}</td>
          <td class="toolbar-row" style="margin: 0">
            <button type="button" class="btn btn--quiet" @click="editZone(z)">Edit<span class="visually-hidden"> {{ z.name }}</span></button>
            <button type="button" class="btn btn--quiet btn--danger" @click="removeZone(z)">Delete<span class="visually-hidden"> {{ z.name }}</span></button>
          </td>
        </tr>
        <tr v-if="!zones.length"><td colspan="4" class="muted">No zones: nothing that needs sending can be bought.</td></tr>
      </tbody>
    </table>
    <button v-if="!zoneDraft" type="button" class="btn" @click="editZone(null)">Add a zone</button>
    <form v-else class="stack" aria-label="Shipping zone" @submit.prevent="saveZone">
      <div class="field"><label for="sz-name">Name</label><input id="sz-name" v-model="zoneDraft.name" type="text" required maxlength="100" /></div>
      <div class="field"><label for="sz-position">Order</label><input id="sz-position" v-model.number="zoneDraft.position" type="number" /></div>
      <div class="field">
        <label for="sz-locations">Locations</label>
        <textarea id="sz-locations" v-model="zoneDraft.locations" rows="3" aria-describedby="sz-locations-hint"></textarea>
        <p id="sz-locations-hint" class="field__hint">One per line: a country (AU), a state (US:CA), or postcodes (40*, 4000...4099). Empty for everywhere else.</p>
      </div>
      <fieldset v-for="(m, i) in zoneDraft.methods" :key="i" class="stack">
        <legend>Method {{ i + 1 }}</legend>
        <div class="field"><label :for="`sz-m${i}-title`">Title</label><input :id="`sz-m${i}-title`" v-model="m.title" type="text" required maxlength="100" /></div>
        <div class="field">
          <label :for="`sz-m${i}-kind`">Kind</label>
          <select :id="`sz-m${i}-kind`" v-model="m.kind"><option value="flat">Flat rate</option><option value="free">Free shipping</option></select>
        </div>
        <template v-if="m.kind === 'flat'">
          <div class="field"><label :for="`sz-m${i}-cost`">Cost</label><input :id="`sz-m${i}-cost`" v-model="m.cost" type="text" inputmode="decimal" /></div>
          <div class="field field--check"><input :id="`sz-m${i}-tax`" v-model="m.taxable" type="checkbox" /><label :for="`sz-m${i}-tax`">Taxed</label></div>
        </template>
        <template v-else>
          <div class="field">
            <label :for="`sz-m${i}-req`">Needs</label>
            <select :id="`sz-m${i}-req`" v-model="m.requires">
              <option value="nothing">Nothing</option>
              <option value="min_amount">A minimum spend</option>
              <option value="coupon">A free-shipping coupon</option>
              <option value="either">A minimum spend or a coupon</option>
              <option value="both">A minimum spend and a coupon</option>
            </select>
          </div>
          <div class="field"><label :for="`sz-m${i}-min`">Minimum spend</label><input :id="`sz-m${i}-min`" v-model="m.min_amount" type="text" inputmode="decimal" /></div>
        </template>
        <button type="button" class="btn btn--quiet btn--danger" @click="zoneDraft.methods.splice(i, 1)">Remove method {{ i + 1 }}</button>
      </fieldset>
      <button type="button" class="btn" @click="zoneDraft.methods.push({ id: '', title: '', kind: 'flat', cost: '', taxable: true, requires: 'nothing', min_amount: '' })">Add a method</button>
      <div class="toolbar-row" style="margin: 0">
        <button type="submit" class="btn btn--primary">Save zone</button>
        <button type="button" class="btn" @click="zoneDraft = null">Cancel</button>
      </div>
    </form>
  </section>
</template>
