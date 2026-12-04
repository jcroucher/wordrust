<script setup lang="ts">
// Orders (E16d). An order's amounts never change: what can be done is mark
// it sent, cancel it while it's unpaid, or refund some or all of it (admins,
// after confirming their password; the money goes back through Stripe).
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, ApiError, money, type Order, type OrderStatus, type StoreSettings } from '../api'
import { announce, store } from '../store'
import { useStepUp } from '../stepUp'

const props = defineProps<{ id?: string }>()
const route = useRoute()
const router = useRouter()

const STATUS_LABELS: Record<OrderStatus, string> = {
  pending: 'Pending',
  awaiting_payment: 'Awaiting payment',
  paid: 'Paid',
  fulfilled: 'Sent',
  partially_refunded: 'Partly refunded',
  refunded: 'Refunded',
  cancelled: 'Cancelled',
  failed: 'Payment failed',
}

const settings = ref<StoreSettings | null>(null)
const orders = ref<Order[]>([])
const next = ref<string | null>(null)
const status = ref<OrderStatus | ''>((route.query.status as OrderStatus) || '')
const error = ref('')
const loading = ref(false)

const order = ref<Order | null>(null)
const tracking = ref('')
const refundAmount = ref('')
const refundReason = ref('')
const busy = ref(false)
const actionError = ref('')
const stepUp = useStepUp()

const decimals = computed(() => settings.value?.decimals ?? 2)
const isAdmin = computed(() => store.user?.role === 'admin')
const m = (v: number) => money(v, decimals.value)
const when = (iso: string | null) => (iso ? new Date(iso).toLocaleString() : '')

async function load(more = false) {
  loading.value = true
  try {
    settings.value ??= await api.storeSettings()
    const r = await api.orders({ status: status.value, before: more ? next.value : null })
    orders.value = more ? [...orders.value, ...r.items] : r.items
    next.value = r.next
    error.value = ''
    if (!more) announce(`${r.items.length}${r.next ? '+' : ''} orders.`)
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the orders.'
  } finally {
    loading.value = false
  }
}

async function open(id: string) {
  actionError.value = ''
  try {
    order.value = await api.order(id)
    tracking.value = ''
    refundAmount.value = ''
    refundReason.value = ''
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : 'Could not load the order.'
  }
}

onMounted(async () => {
  await load()
  if (props.id) await open(props.id)
})
watch(status, () => {
  router.replace({ query: status.value ? { status: status.value } : {} })
  load()
})
watch(
  () => props.id,
  (id) => (id ? open(id) : (order.value = null)),
)

async function act(what: string, run: () => Promise<Order>) {
  busy.value = true
  actionError.value = ''
  try {
    const o = await run()
    order.value = { ...o, events: order.value?.events }
    await open(o.id)
    announce(`Order ${o.number}: ${what}.`)
    await load()
  } catch (e) {
    actionError.value = stepUp.message(e, 'That didn’t work.')
    announce(actionError.value)
  } finally {
    busy.value = false
  }
}

function fulfil() {
  const o = order.value!
  act('marked sent', () => api.fulfilOrder(o.id, tracking.value.trim()))
}

function cancel() {
  const o = order.value!
  if (!window.confirm(`Cancel order ${o.number}? Its stock is released.`)) return
  act('cancelled', () => api.cancelOrder(o.id))
}

function refund() {
  const o = order.value!
  act(`refunded ${refundAmount.value} ${o.currency}`, async () => {
    await stepUp.ensure()
    return api.refundOrder(o.id, refundAmount.value.trim(), refundReason.value.trim())
  })
}

const canFulfil = computed(() => order.value?.status === 'paid')
const canCancel = computed(() => ['pending', 'awaiting_payment', 'failed'].includes(order.value?.status ?? ''))
const canRefund = computed(() => isAdmin.value && ['paid', 'fulfilled', 'partially_refunded'].includes(order.value?.status ?? ''))
</script>

<template>
  <div class="page-head">
    <h1>Orders</h1>
  </div>
  <p v-if="settings && !settings.enabled" class="alert" role="status">The store is switched off: nothing can be bought until it's switched on in <RouterLink to="/store/settings">Store settings</RouterLink>.</p>
  <p v-if="error" class="alert alert--error" role="alert">{{ error }}</p>

  <div class="field" style="max-width: 16rem">
    <label for="ord-status">Show</label>
    <select id="ord-status" v-model="status">
      <option value="">All orders</option>
      <option v-for="(label, key) in STATUS_LABELS" :key="key" :value="key">{{ label }}</option>
    </select>
  </div>

  <table class="list">
    <caption class="visually-hidden">Orders, newest first</caption>
    <thead>
      <tr>
        <th scope="col">Order</th>
        <th scope="col">Placed</th>
        <th scope="col">Customer</th>
        <th scope="col">Status</th>
        <th scope="col">Total</th>
      </tr>
    </thead>
    <tbody>
      <tr v-for="o in orders" :key="o.id" :aria-current="order?.id === o.id ? 'true' : undefined">
        <td><RouterLink :to="`/store/orders/${o.id}`">{{ o.number }}</RouterLink><div v-if="o.origin" class="muted">Imported</div></td>
        <td>{{ when(o.created_at) }}</td>
        <td>{{ o.email }}</td>
        <td>{{ STATUS_LABELS[o.status] }}</td>
        <td>{{ m(o.total) }} {{ o.currency }}</td>
      </tr>
      <tr v-if="!loading && !orders.length">
        <td colspan="5" class="muted">No orders{{ status ? ' with that status' : ' yet' }}.</td>
      </tr>
    </tbody>
  </table>
  <button v-if="next" type="button" class="btn" :disabled="loading" @click="load(true)">Show older orders</button>

  <section v-if="order" class="card stack" aria-labelledby="ord-title">
    <h2 id="ord-title" style="margin: 0">Order {{ order.number }} <span class="muted">· {{ STATUS_LABELS[order.status] }}</span></h2>
    <p class="muted" style="margin: 0">Placed {{ when(order.created_at) }} by {{ order.email }}<template v-if="order.paid_at"> · paid {{ when(order.paid_at) }}</template><template v-if="order.payment_ref"> · {{ order.payment_provider }} {{ order.payment_ref }}</template></p>
    <table class="list">
      <caption class="visually-hidden">Items</caption>
      <thead><tr><th scope="col">Item</th><th scope="col">SKU</th><th scope="col">Qty</th><th scope="col">Total</th></tr></thead>
      <tbody>
        <tr v-for="l in order.lines" :key="l.variant + l.sku"><td>{{ l.title }}</td><td><code>{{ l.sku }}</code></td><td>{{ l.qty }}</td><td>{{ m(l.total) }}</td></tr>
      </tbody>
    </table>
    <dl class="submission">
      <dt>Subtotal</dt><dd>{{ m(order.subtotal) }} {{ order.currency }}</dd>
      <template v-if="order.discount_total"><dt>Discount</dt><dd>−{{ m(order.discount_total) }}<template v-if="order.discount_lines.length"> ({{ order.discount_lines.map((d) => d.code).join(', ') }})</template></dd></template>
      <dt>Shipping</dt><dd>{{ m(order.shipping_total) }}<template v-if="order.shipping_lines.length"> ({{ order.shipping_lines[0]!.title }})</template></dd>
      <dt>Tax</dt><dd>{{ m(order.tax_total) }}<template v-for="t in order.tax_lines" :key="t.rate_id"> · {{ t.label }} {{ m(t.amount) }}</template></dd>
      <dt>Total</dt><dd><strong>{{ m(order.total) }} {{ order.currency }}</strong></dd>
      <template v-if="order.refunded_total"><dt>Refunded</dt><dd>{{ m(order.refunded_total) }}</dd></template>
      <template v-if="order.shipping_address"><dt>Send to</dt><dd style="white-space: pre-line">{{ [order.shipping_address.name, order.shipping_address.line1, order.shipping_address.line2, `${order.shipping_address.city} ${order.shipping_address.state} ${order.shipping_address.postcode}`, order.shipping_address.country].filter(Boolean).join('\n') }}</dd></template>
      <template v-if="order.note"><dt>Note</dt><dd style="white-space: pre-wrap">{{ order.note }}</dd></template>
    </dl>

    <p v-if="actionError" class="alert alert--error" role="alert">{{ actionError }}</p>
    <form v-if="canFulfil" class="toolbar-row" style="margin: 0; align-items: end" @submit.prevent="fulfil">
      <div class="field" style="margin: 0">
        <label for="ord-tracking">Tracking number (optional)</label>
        <input id="ord-tracking" v-model="tracking" type="text" maxlength="200" />
      </div>
      <button type="submit" class="btn btn--primary" :disabled="busy">Mark sent</button>
    </form>
    <div v-if="canCancel" class="toolbar-row" style="margin: 0">
      <button type="button" class="btn btn--danger" :disabled="busy" @click="cancel">Cancel order</button>
    </div>
    <form v-if="canRefund" class="stack" @submit.prevent="refund" aria-labelledby="ord-refund">
      <h3 id="ord-refund" style="margin: 0">Refund</h3>
      <div class="field">
        <label for="ord-amount">Amount ({{ order.currency }})</label>
        <input id="ord-amount" v-model="refundAmount" type="text" inputmode="decimal" required aria-describedby="ord-amount-hint" />
        <p id="ord-amount-hint" class="field__hint">Up to {{ m(order.total - order.refunded_total) }}. It goes back through Stripe.</p>
      </div>
      <div class="field">
        <label for="ord-reason">Reason (for your records)</label>
        <input id="ord-reason" v-model="refundReason" type="text" maxlength="500" />
      </div>
      <div v-if="stepUp.needsPassword.value" class="field">
        <label for="ord-password">Your password</label>
        <input id="ord-password" v-model="stepUp.password.value" type="password" autocomplete="current-password" required />
      </div>
      <button type="submit" class="btn btn--danger" :disabled="busy">Refund</button>
    </form>

    <details v-if="order.events?.length">
      <summary>History</summary>
      <ol class="stack">
        <li v-for="(e, i) in order.events" :key="i">{{ when(e.at) }}: {{ e.kind }}</li>
      </ol>
    </details>
  </section>
</template>
