import { describe, expect, it } from "vitest";
import {
  formatMoneyE7,
  formatPlainDollars,
  parseDollarsToE7,
  percentOf,
  sumE7,
} from "./money";
import { formatCostE7 } from "./format";

describe("formatMoneyE7 (two decimals, rounded up, integer arithmetic)", () => {
  it("shows cents, and rounds any part of a cent up so a cost is never shown as less", () => {
    expect(formatMoneyE7(0)).toBe("$0.00");
    expect(formatMoneyE7(1)).toBe("$0.01");
    expect(formatMoneyE7(10_000_000)).toBe("$1.00");
    expect(formatMoneyE7(5_000_000)).toBe("$0.50");
    expect(formatMoneyE7(123_456_789)).toBe("$12.35");
    expect(formatMoneyE7(99_999_999)).toBe("$10.00");
    expect(formatMoneyE7(123_000)).toBe("$0.02");
    expect(formatMoneyE7(-123_000)).toBe("-$0.02");
  });

  it("is exact where floating point is not", () => {
    // 0.1 + 0.2 in dollars is 0.30000000000000004 as a float; in units it is exact.
    expect(formatMoneyE7(1_000_000 + 2_000_000)).toBe("$0.30");
    // 1.005 * 100 is 100.49999999999999 as a float: a naive toFixed(2) says $1.00.
    expect(formatMoneyE7(10_050_000)).toBe("$1.01");
    expect(formatMoneyE7(10_000_001)).toBe("$1.01");
  });

  it("handles very large amounts and groups thousands", () => {
    expect(formatMoneyE7(Number.MAX_SAFE_INTEGER)).toBe("$900,719,925.48");
    expect(formatMoneyE7(12_345_678_900_000)).toBe("$1,234,567.89");
  });

  it("shows something sensible for values that are not whole units", () => {
    expect(formatMoneyE7(Number.NaN)).toBe("—");
    expect(formatMoneyE7(1.5)).toBe("—");
    expect(formatMoneyE7(Number.POSITIVE_INFINITY)).toBe("—");
  });

  it("the shared run-cost formatter rounds the same way and keeps unknown as null, never $0.00", () => {
    expect(formatCostE7(null)).toBeNull();
    expect(formatCostE7(undefined)).toBeNull();
    expect(formatCostE7(0)).toBe("$0.00");
    expect(formatCostE7(10_050_000)).toBe("$1.01");
  });
});

describe("parseDollarsToE7", () => {
  const ok = (text: string) => {
    const r = parseDollarsToE7(text);
    if (!r.ok) throw new Error(`expected ${text} to parse: ${r.error}`);
    return r.e7;
  };

  it("parses plain amounts without floating-point error", () => {
    expect(ok("0")).toBe(0);
    expect(ok("25")).toBe(250_000_000);
    expect(ok("0.1")).toBe(1_000_000);
    expect(ok("0.30")).toBe(3_000_000);
    expect(ok("1.005")).toBe(10_050_000);
    expect(ok("19.99")).toBe(199_900_000);
    expect(ok("0.0000001")).toBe(1);
    expect(ok("  12.50  ")).toBe(125_000_000);
    expect(ok("0012.5")).toBe(125_000_000);
  });

  it("round-trips with the formatter for awkward values", () => {
    for (const text of ["0.07", "1.1", "4.35", "8.2", "123456.7890123", "0.0000001"]) {
      expect(formatPlainDollars(ok(text))).toBe(text.replace(/^0+(?=\d)/, ""));
    }
  });

  it("rejects what is not a plain non-negative amount and says why", () => {
    const bad: Array<[string, RegExp]> = [
      ["", /enter an amount/i],
      ["   ", /enter an amount/i],
      ["-5", /negative/i],
      ["-0.01", /negative/i],
      ["$5", /digits/i],
      ["1,000", /digits/i],
      ["1e3", /digits/i],
      ["abc", /digits/i],
      ["1.2.3", /digits/i],
      [".5", /digits/i],
      ["5.", /digits/i],
      ["+5", /digits/i],
      ["0x10", /digits/i],
      ["５", /digits/i],
      ["0.00000001", /at most 7 decimal/i],
      ["999999999999999999", /too large/i],
    ];
    for (const [text, why] of bad) {
      const r = parseDollarsToE7(text);
      expect(r.ok, `"${text}" should be rejected`).toBe(false);
      if (!r.ok) expect(r.error, `"${text}"`).toMatch(why);
    }
  });

  it("accepts up to the largest amount that is stored exactly", () => {
    expect(ok("900719925.4740991")).toBe(Number.MAX_SAFE_INTEGER);
    expect(parseDollarsToE7("900719925.4740992").ok).toBe(false);
  });
});

describe("percentOf and sumE7", () => {
  it("computes whole percents with integers", () => {
    expect(percentOf(0, 100)).toBe(0);
    expect(percentOf(79_999_999, 100_000_000)).toBe(79);
    expect(percentOf(80_000_000, 100_000_000)).toBe(80);
    expect(percentOf(250_000_000, 100_000_000)).toBe(250);
    expect(percentOf(1, 0)).toBe(100);
    expect(percentOf(0, 0)).toBe(0);
  });

  it("sums without drift", () => {
    expect(sumE7([1_000_000, 2_000_000])).toBe(3_000_000);
    expect(sumE7([Number.MAX_SAFE_INTEGER, 0])).toBe(Number.MAX_SAFE_INTEGER);
    expect(sumE7([])).toBe(0);
  });
});
