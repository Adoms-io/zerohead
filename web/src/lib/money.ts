/**
 * Exact money. The server counts in units of $0.0000001 (`_e7`), whole numbers. Nothing here
 * goes through floating point: amounts are split and joined as integers (BigInt) and text.
 */

export const E7_PER_DOLLAR = 10_000_000;
const E7 = 10_000_000n;
const MAX_DECIMALS = 7;

function toBigInt(e7: number): bigint | null {
  if (!Number.isFinite(e7) || !Number.isInteger(e7)) return null;
  return BigInt(e7);
}

function groupThousands(digits: string): string {
  return digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/**
 * "$12.50", "$0.0123", "$1,234,567.8901234". Shows at least two decimals and as many more as
 * the amount needs (up to seven), so a displayed amount is always exactly the stored amount.
 * Returns "—" for something that is not a whole number of units.
 */
export function formatMoneyE7(e7: number): string {
  const value = toBigInt(e7);
  if (value === null) return "—";
  const negative = value < 0n;
  const abs = negative ? -value : value;
  const dollars = abs / E7;
  const fraction = (abs % E7).toString().padStart(MAX_DECIMALS, "0");
  let decimals = fraction.replace(/0+$/, "");
  if (decimals.length < 2) decimals = decimals.padEnd(2, "0");
  return `${negative ? "-" : ""}$${groupThousands(dollars.toString())}.${decimals}`;
}

/** Like {@link formatMoneyE7} but for the unknown price: never "$0.00". */
export function formatPricedOrNull(e7: number | null | undefined): string | null {
  if (e7 === null || e7 === undefined) return null;
  return formatMoneyE7(e7);
}

export type ParsedDollars =
  | { ok: true; e7: number }
  | { ok: false; error: string };

/**
 * Parses what the owner typed ("12", "12.5", "0.0000001") into whole units of $0.0000001.
 * Only a plain non-negative decimal is accepted: digits, optionally a dot and one to seven
 * more digits. No sign, no currency symbol, no thousands separator, no exponent.
 */
export function parseDollarsToE7(input: string): ParsedDollars {
  const text = input.trim();
  if (text === "") {
    return { ok: false, error: "Enter an amount in dollars, like 25 or 12.50." };
  }
  if (text.startsWith("-")) {
    return { ok: false, error: "The amount cannot be negative." };
  }
  if (!/^\d+(\.\d+)?$/.test(text)) {
    return {
      ok: false,
      error:
        "Use only digits and one decimal point, like 25 or 12.50. Leave out $, commas and spaces.",
    };
  }
  const [whole = "0", fraction = ""] = text.split(".");
  if (fraction.length > MAX_DECIMALS) {
    return {
      ok: false,
      error: `Use at most ${MAX_DECIMALS} decimal places (the smallest unit is $0.0000001).`,
    };
  }
  const units = BigInt(whole) * E7 + BigInt(fraction.padEnd(MAX_DECIMALS, "0") || "0");
  if (units > BigInt(Number.MAX_SAFE_INTEGER)) {
    return { ok: false, error: "That amount is too large." };
  }
  return { ok: true, e7: Number(units) };
}

/** Whole-number percent (rounded down) of `part` in `whole`, computed with integers. */
export function percentOf(part: number, whole: number): number {
  const p = toBigInt(part);
  const w = toBigInt(whole);
  if (p === null || w === null || p <= 0n) return 0;
  if (w <= 0n) return 100;
  return Number((p * 100n) / w);
}

/** Sums whole-unit amounts exactly. */
export function sumE7(values: readonly number[]): number {
  let total = 0n;
  for (const value of values) {
    const big = toBigInt(value);
    if (big !== null) total += big;
  }
  return Number(total);
}

/** "12.5", "0.0000001", "25": the exact amount as plain text a person can edit and re-parse. */
export function formatPlainDollars(e7: number): string {
  const value = toBigInt(e7);
  if (value === null || value < 0n) return "";
  const dollars = value / E7;
  const decimals = (value % E7).toString().padStart(MAX_DECIMALS, "0").replace(/0+$/, "");
  return decimals ? `${dollars}.${decimals}` : `${dollars}`;
}
