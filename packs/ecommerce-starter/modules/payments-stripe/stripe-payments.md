# Stripe Payments Module Rules

- `STRIPE_SECRET_KEY` must use `sk_test_*` in `sandbox` and `sk_live_*` in `live`.
- Generate deterministic idempotency keys (`Idempotency-Key`) from `order_id` on every Stripe API mutation.
- Verify `Stripe-Signature` on `/webhooks/stripe` before transitioning any order to `paid`.
