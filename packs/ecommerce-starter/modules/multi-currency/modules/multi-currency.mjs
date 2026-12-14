// Integer basis-point currency conversion & coupon helper (`i18n/multi-currency` Feature Module).
const FX_RATES_BPS = {
  USD: 10_000,
  EUR: 9_200,
  GBP: 7_900,
  JPY: 1_520_000,
};

export function convertMinorUnitsInteger(amountCentsUsd, targetCurrency = "USD") {
  const rateBps = FX_RATES_BPS[targetCurrency] ?? 10_000;
  return Math.trunc((amountCentsUsd * rateBps) / 10_000);
}

export function applyCouponIntegerCents(subtotalCents, discountBps) {
  const clampedBps = Math.max(0, Math.min(10_000, Math.trunc(discountBps)));
  const discountCents = Math.trunc((subtotalCents * clampedBps) / 10_000);
  return {
    discount_cents: discountCents,
    final_cents: Math.max(0, subtotalCents - discountCents),
  };
}
