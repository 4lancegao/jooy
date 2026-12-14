// Stripe Sandbox & Live Checkout Session helper (`payments/stripe` Feature Module).
import crypto from "node:crypto";

export function assertStripeProfileSafety(secretKey, envProfile = "sandbox") {
  if (!secretKey) return;
  if (envProfile === "sandbox" && secretKey.startsWith("sk_live_")) {
    throw new Error("ENV_PREFIX_VIOLATION: sk_live_ key is forbidden in sandbox profile");
  }
  if (envProfile === "live" && secretKey.startsWith("sk_test_")) {
    throw new Error("ENV_PREFIX_VIOLATION: sk_test_ key is forbidden in live profile");
  }
}

export function buildIdempotencyKey(orderId, step = "checkout") {
  return crypto.createHash("sha256").update(`${orderId}:${step}`).digest("hex").slice(0, 32);
}
