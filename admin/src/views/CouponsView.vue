<script setup lang="ts">
// Coupons and stock (E16d). Editors and admins. A coupon that's been used is
// switched off rather than deleted, so its orders still name it. Stock is
// per variant: untracked means there's always enough.
import { onMounted, ref } from 'vue'
import { api, ApiError, type Coupon, type CouponInput, type ObjectSummary, type Stock } from '../api'
import { announce } from '../store'

const coupons = ref<Coupon[]>([])
const error = ref('')
const notice = ref('')

const draft = ref<CouponInput | null>(null)
const editing = ref<string | null>(null)

async function load() {
  try {
    coupons.value = await api.coupons()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the coupons.'
  }
}

function say(what: string) {
  error.value = ''
  notice.value = what
  announce(what)
}

function fail(e: unknown, fallback: string) {
  error.value = e instanceof ApiError ? (e.fields && Object.keys(e.fields).length ? Object.values(e.fields).join(' ') : e.message) : fallback
  announce(`Not saved: ${error.value}`)
}

function edit(c: Coupon | null) {
  editing.value = c?.code ?? null
  draft.value = c ? { ...c } : { code: '', kind: 'percent', amount: '', free_shipping: false, exclude_sale_items: false, individual_use: false, enabled: true }
}

async function save() {
  try {
    const c = await api.saveCoupon(editing.value, draft.value!)
    draft.value = null
    await load()
    say(`Saved the coupon ${c.code}.`)
  } catch (e) {
    fail(e, 'Could not save the coupon.')
  }
}

async function remove(c: Coupon) {
  if (!window.confirm(c.usage_count ? `Switch off ${c.code}? It's been used, so it's kept for its orders.` : `Delete ${c.code}?`)) return
  try {
    await api.deleteCoupon(c.code)
    await load()
    say(c.usage_count ? `Switched off ${c.code}.` : `Deleted ${c.code}.`)
  } catch (e) {
    fail(e, 'Could not delete it.')
  }
}

const KIND: Record<Coupon['kind'], string> = { percent: '% off', fixed_cart: 'off the cart', fixed_product: 'off each item' }

// ---- Stock ------------------------------------------------------------------------
interface Row {
  variant: ObjectSummary
  stock: Stock | null
  onHand: string | number
  policy: Stock['policy']
}
const rows = ref<Row[]>([])

async function loadStock() {
  try {
    const page = await api.listObjects('commerce.variant', { limit: 100 })
    rows.value = await Promise.all(
      page.items.map(async (v) => {
        const s = await api.stock(v.id)
        return { variant: v, stock: s.stock, onHand: s.stock ? String(s.stock.on_hand) : '', policy: s.stock?.policy ?? 'deny' }
      }),
    )
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the stock.'
  }
}

async function saveStock(r: Row) {
  const title = String(r.variant.title ?? r.variant.id)
  try {
    // A number input's v-model gives a number once something's typed.
    const n = String(r.onHand ?? '').trim()
    const res = await api.setStock(r.variant.id, n === '' ? null : { on_hand: Number(n), policy: r.policy, low_stock: null })
    r.stock = res.stock
    say(res.tracked ? `${title}: ${n} on hand.` : `${title}: stock not tracked.`)
  } catch (e) {
    fail(e, 'Could not save the stock.')
  }
}

onMounted(() => Promise.all([load(), loadStock()]))
</script>

<template>
  <div class="page-head">
    <h1>Coupons and stock</h1>
    <button type="button" class="btn btn--primary" @click="edit(null)">New coupon</button>
  </div>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>
  <p v-else-if="notice" class="alert" role="status">{{ notice }}</p>

  <form v-if="draft" class="card stack" aria-labelledby="cp-edit" @submit.prevent="save">
    <h2 id="cp-edit" style="margin: 0">{{ editing ? `Edit ${editing}` : 'New coupon' }}</h2>
    <div class="field">
      <label for="cp-code">Code</label>
      <input id="cp-code" v-model="draft.code" type="text" maxlength="64" required :disabled="!!editing" aria-describedby="cp-code-hint" />
      <p id="cp-code-hint" class="field__hint">Shoppers can type it in any case. No spaces.</p>
    </div>
    <div class="field">
      <label for="cp-kind">Discount</label>
      <select id="cp-kind" v-model="draft.kind">
        <option value="percent">A percentage off</option>
        <option value="fixed_cart">An amount off the cart</option>
        <option value="fixed_product">An amount off each item</option>
      </select>
    </div>
    <div class="field">
      <label for="cp-amount">{{ draft.kind === 'percent' ? 'Percentage' : 'Amount' }}</label>
      <input id="cp-amount" v-model="draft.amount" type="text" inputmode="decimal" required />
    </div>
    <div class="field field--check"><input id="cp-free" v-model="draft.free_shipping" type="checkbox" /><label for="cp-free">Also gives free shipping (where a zone offers it with a coupon)</label></div>
    <div class="field field--check"><input id="cp-sale" v-model="draft.exclude_sale_items" type="checkbox" /><label for="cp-sale">Not on items already on sale</label></div>
    <div class="field field--check"><input id="cp-solo" v-model="draft.individual_use" type="checkbox" /><label for="cp-solo">Can't be combined with other coupons</label></div>
    <div class="field field--check"><input id="cp-enabled" v-model="draft.enabled" type="checkbox" /><label for="cp-enabled">On</label></div>
    <div class="toolbar-row" style="margin: 0">
      <button type="submit" class="btn btn--primary">Save coupon</button>
      <button type="button" class="btn" @click="draft = null">Cancel</button>
    </div>
  </form>

  <table class="list">
    <caption class="visually-hidden">Coupons</caption>
    <thead><tr><th scope="col">Code</th><th scope="col">Discount</th><th scope="col">Used</th><th scope="col">State</th><th scope="col"><span class="visually-hidden">Actions</span></th></tr></thead>
    <tbody>
      <tr v-for="c in coupons" :key="c.code">
        <td><code>{{ c.code }}</code></td>
        <td>{{ c.kind === 'percent' ? `${Number(c.amount)}${KIND[c.kind]}` : `${c.amount} ${KIND[c.kind]}` }}<span v-if="c.free_shipping" class="muted"> + free shipping</span></td>
        <td>{{ c.usage_count }}</td>
        <td>{{ c.enabled ? 'On' : 'Off' }}</td>
        <td class="toolbar-row" style="margin: 0">
          <button type="button" class="btn btn--quiet" @click="edit(c)">Edit<span class="visually-hidden"> {{ c.code }}</span></button>
          <button type="button" class="btn btn--quiet btn--danger" @click="remove(c)">{{ c.usage_count ? 'Switch off' : 'Delete' }}<span class="visually-hidden"> {{ c.code }}</span></button>
        </td>
      </tr>
      <tr v-if="!coupons.length"><td colspan="5" class="muted">No coupons.</td></tr>
    </tbody>
  </table>

  <section class="stack" aria-labelledby="stock-title">
    <h2 id="stock-title">Stock</h2>
    <p class="muted" style="margin: 0">Leave a variant's number empty to stop tracking it. Unpaid orders hold their items for two hours.</p>
    <table class="list">
      <caption class="visually-hidden">Stock by variant</caption>
      <thead><tr><th scope="col">Variant</th><th scope="col">On hand</th><th scope="col">Held for unpaid orders</th><th scope="col">When it runs out</th><th scope="col"><span class="visually-hidden">Actions</span></th></tr></thead>
      <tbody>
        <tr v-for="r in rows" :key="r.variant.id">
          <td>{{ r.variant.title }}</td>
          <td><label :for="`stk-${r.variant.id}`" class="visually-hidden">On hand: {{ r.variant.title }}</label><input :id="`stk-${r.variant.id}`" v-model="r.onHand" type="number" inputmode="numeric" style="max-width: 7rem" placeholder="Not tracked" /></td>
          <td>{{ r.stock?.reserved ?? '–' }}</td>
          <td>
            <label :for="`pol-${r.variant.id}`" class="visually-hidden">When {{ r.variant.title }} runs out</label>
            <select :id="`pol-${r.variant.id}`" v-model="r.policy"><option value="deny">Stop selling</option><option value="allow_backorder">Keep selling (backorder)</option></select>
          </td>
          <td><button type="button" class="btn btn--quiet" @click="saveStock(r)">Save<span class="visually-hidden"> stock for {{ r.variant.title }}</span></button></td>
        </tr>
        <tr v-if="!rows.length"><td colspan="5" class="muted">No variants yet: add products and their variants first.</td></tr>
      </tbody>
    </table>
  </section>
</template>
