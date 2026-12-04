// A stand-in for Stripe Checkout in e2e (M9 DoD 9.1, 9.2): the API calls
// `cms` makes (create and fetch a session, refund), a hosted payment page,
// and signed webhooks, as Stripe sends them. Running the same specs against
// Stripe's real test mode needs the owner's test keys and is left to them
// (docs/migration/commerce.md, As built).
//
// The page at /pay/<session> has one button: paying marks the session paid,
// sends `checkout.session.completed` to the site's webhook (signed with the
// webhook secret, as Stripe does), and redirects to the session's success
// URL. Every event sent is kept, so a spec can replay them.
import { createHmac } from 'node:crypto'
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http'

export const WEBHOOK_SECRET = 'whsec_e2e_standin_secret'
export const SECRET_KEY = 'sk_test_e2e_standin'

interface Session {
  id: string
  url: string
  payment_status: 'paid' | 'unpaid'
  status: 'open' | 'complete'
  amount_total: number
  currency: string
  payment_intent: string
  metadata: { order: string }
  success_url: string
  cancel_url: string
  customer_email: string
}

export interface StandIn {
  url: string
  close(): Promise<void>
}

function body(req: IncomingMessage): Promise<string> {
  return new Promise((ok) => {
    let s = ''
    req.on('data', (c) => (s += c))
    req.on('end', () => ok(s))
  })
}

function json(res: ServerResponse, status: number, v: unknown) {
  res.writeHead(status, { 'Content-Type': 'application/json' })
  res.end(JSON.stringify(v))
}

/** Stripe's signature header for `payload` at `t`. */
export function sign(payload: string, t = Math.floor(Date.now() / 1000)): string {
  const v1 = createHmac('sha256', WEBHOOK_SECRET).update(`${t}.${payload}`).digest('hex')
  return `t=${t},v1=${v1}`
}

export function startStandIn(site: () => string): Promise<StandIn> {
  const sessions = new Map<string, Session>()
  const keys = new Map<string, string>()
  const events: { id: string; payload: string }[] = []
  let n = 0

  async function deliver(type: string, object: unknown) {
    const id = `evt_standin_${events.length + 1}`
    const payload = JSON.stringify({ id, type, data: { object } })
    events.push({ id, payload })
    await fetch(`${site()}/commerce/webhooks/stripe`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'Stripe-Signature': sign(payload) },
      body: payload,
    })
  }

  const server: Server = createServer(async (req, res) => {
    const url = new URL(req.url ?? '/', 'http://standin')
    const authorised = req.headers.authorization === `Bearer ${SECRET_KEY}`
    if (url.pathname === '/v1/checkout/sessions' && req.method === 'POST') {
      if (!authorised) return json(res, 401, { error: { message: 'Invalid API Key provided' } })
      const form = new URLSearchParams(await body(req))
      const key = String(req.headers['idempotency-key'] ?? '')
      const known = keys.get(key)
      if (known) return json(res, 200, sessions.get(known))
      n += 1
      const id = `cs_test_standin_${n}`
      const s: Session = {
        id,
        url: `http://${req.headers.host}/pay/${id}`,
        payment_status: 'unpaid',
        status: 'open',
        amount_total: Number(form.get('line_items[0][price_data][unit_amount]')),
        currency: form.get('line_items[0][price_data][currency]') ?? '',
        payment_intent: `pi_test_standin_${n}`,
        metadata: { order: form.get('metadata[order]') ?? '' },
        success_url: form.get('success_url') ?? '',
        cancel_url: form.get('cancel_url') ?? '',
        customer_email: form.get('customer_email') ?? '',
      }
      sessions.set(id, s)
      keys.set(key, id)
      return json(res, 200, s)
    }
    const got = /^\/v1\/checkout\/sessions\/([\w]+)$/.exec(url.pathname)
    if (got && req.method === 'GET') {
      if (!authorised) return json(res, 401, { error: { message: 'Invalid API Key provided' } })
      const s = sessions.get(got[1]!)
      return s ? json(res, 200, s) : json(res, 404, { error: { message: 'No such checkout session' } })
    }
    if (url.pathname === '/v1/refunds' && req.method === 'POST') {
      if (!authorised) return json(res, 401, { error: { message: 'Invalid API Key provided' } })
      const form = new URLSearchParams(await body(req))
      return json(res, 200, { id: `re_standin_${Date.now()}`, amount: Number(form.get('amount')), payment_intent: form.get('payment_intent') })
    }
    // The hosted payment page.
    const pay = /^\/pay\/([\w]+)$/.exec(url.pathname)
    if (pay) {
      const s = sessions.get(pay[1]!)
      if (!s) return json(res, 404, { error: { message: 'No such session' } })
      if (req.method === 'POST') {
        s.payment_status = 'paid'
        s.status = 'complete'
        await deliver('checkout.session.completed', s)
        res.writeHead(303, { Location: s.success_url.replace('{CHECKOUT_SESSION_ID}', s.id) })
        return res.end()
      }
      const amount = (s.amount_total / 100).toFixed(2)
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
      return res.end(`<!doctype html><html lang="en"><title>Pay (stand-in)</title><main><h1>Pay ${amount} ${s.currency.toUpperCase()}</h1>
        <form method="post"><button type="submit">Pay</button></form><p><a href="${s.cancel_url}">Back to the shop</a></p></main></html>`)
    }
    // For specs: the events sent so far.
    if (url.pathname === '/_events') return json(res, 200, events)
    json(res, 404, { error: { message: 'Unrecognized request URL' } })
  })
  return new Promise((ok) => {
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as { port: number }
      ok({ url: `http://127.0.0.1:${port}`, close: () => new Promise((done) => server.close(() => done())) })
    })
  })
}
