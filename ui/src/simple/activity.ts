// The Portfolio's recent activity: fills and holding-cost payments, in words.
import type { Fill, FundingPayment } from "../api/types";

export interface ActivityRow {
  ts: number;
  text: string;
  /** what it did to the balance, when it did something: a closing gain or loss, a holding cost */
  amount: number | null;
}

const n = (v: string | number): number => {
  const x = typeof v === "number" ? v : parseFloat(v);
  return Number.isFinite(x) ? x : 0;
};
const money = (v: number) => `$${Math.abs(v).toFixed(2)}`;
const contracts = (q: number) => `${q.toLocaleString("en-US")} contract${q === 1 ? "" : "s"}`;

/** Newest first. A funding payment's amount is positive when the account paid it. */
export function activity(
  fills: Fill[],
  payments: FundingPayment[],
  name: (symbol: string) => string,
  price: (symbol: string, value: string) => string,
  limit = 20,
): ActivityRow[] {
  const rows: ActivityRow[] = [
    ...fills.map((f) => {
      const realized = n(f.realized);
      const what = `${contracts(Math.abs(n(f.qty)))} of ${name(f.market)} at ${price(f.market, f.price)}`;
      return {
        ts: f.ts,
        // a market that closed for good (a college player who left) settles everyone at its fair value
        text: f.role === "settlement" ? `Settled ${what} as the market closed` : `${f.side === "buy" ? "Bought" : "Sold"} ${what}`,
        amount: realized !== 0 ? realized : null,
      };
    }),
    ...payments.map((p) => {
      const paid = n(p.amount);
      return {
        ts: p.ts,
        text: paid > 0 ? `Paid ${money(paid)} to hold ${name(p.market)}` : `Earned ${money(paid)} for holding ${name(p.market)}`,
        amount: -paid,
      };
    }),
  ];
  return rows.sort((a, b) => b.ts - a.ts).slice(0, limit);
}
