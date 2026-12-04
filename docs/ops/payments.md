# Payments (Stripe)

The store takes payment through Stripe Checkout: the shopper pays on Stripe's hosted page, so card details never reach the site (docs/migration/commerce.md §4.2). Nothing here is legal, tax or PCI advice.

## Setting it up

1. In Stripe, create a restricted or secret key (`rk_…` or `sk_…`). It needs Checkout Sessions (write) and Refunds (write).
2. In Stripe, add a webhook endpoint for `https://<your site>/commerce/webhooks/stripe` with these events:
   - `checkout.session.completed`
   - `checkout.session.async_payment_succeeded`
   - `checkout.session.async_payment_failed`
   - `checkout.session.expired`
   - `charge.refunded`

   Copy its signing secret (`whsec_…`). Store settings → Payments shows the exact address and event list.
3. In the admin, open Store settings → Payments, paste both, and confirm your password. You must be an admin.
   - The values are sealed with the master key.
   - They're never shown again; the screen only says whether each is set.
   - The audit log names the setting that changed, never its value.
4. Switch the store on (Store settings → The store → Open).

Use test-mode keys first. A test card such as `4242 4242 4242 4242` then completes a checkout end to end.

## How payment is confirmed

- **The webhook.** Stripe's signed `checkout.session.completed` marks the order paid. A notice that is replayed, or arrives twice under different event ids, changes nothing.
- **The return page.** When the shopper comes back to their order page, the site asks Stripe directly. A lost webhook doesn't leave a paid order unpaid.
- **The sweep.** Every ten minutes, unpaid orders older than two hours are checked with Stripe, then cancelled and their stock released. If Stripe can't be reached, the order waits, for up to a day.
- **Mismatches.** A payment whose amount or currency differs from the order's, or that arrives after the order was cancelled, isn't applied. It's recorded as a mismatch in the audit log (`commerce.payment_mismatch`) for you to refund or settle by hand.

## Refunds

Refunds are made from Orders by an admin, after confirming their password. They go through Stripe with an idempotency key. A refund made in Stripe's dashboard is picked up from `charge.refunded` and recorded once.

## PCI

Hosted Checkout keeps card data off the site, which is the basis for SAQ-A eligibility. Eligibility isn't automatic: it's yours to confirm with your acquirer or QSA. What the site does:

- The checkout pages load no third-party script.
- Their Content-Security-Policy allows forms to post only to the site and to `https://checkout.stripe.com`.

## Testing without Stripe

`CMS_STRIPE_API` points the Stripe client somewhere other than `https://api.stripe.com`. The e2e suite uses it for a stand-in that serves the API, a hosted payment page and signed webhooks (`e2e/stripe-standin.ts`). When it's set, the checkout pages allow that origin instead of Stripe Checkout's. Never set it in production.
