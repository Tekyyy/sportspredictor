// Quotes from the desk (RFQ markets): small pure helpers, shared by both views. No imports, so
// the tests can load this file directly.

export interface QuoteLike {
  qty: string;
  bid: string | null;
  ask: string | null;
  maxBuyQty: string;
  maxSellQty: string;
  createdMs: number;
  expiresMs: number;
}

/** One side of a quote: buying pays the ask, selling gets the bid. `max` is the most the desk can
 *  do on that side right now (contracts); `price` is null when the quote's size is more than that. */
export function quoteSide(q: QuoteLike, side: "buy" | "sell"): { price: number | null; max: number } {
  const px = side === "buy" ? q.ask : q.bid;
  return { price: px === null ? null : Number(px), max: Number(side === "buy" ? q.maxBuyQty : q.maxSellQty) };
}

/** When a quote runs out on this machine: its lifetime, counted from when it arrived, so a clock
 *  that differs from the server's doesn't shorten or stretch it. */
export function localExpiry(q: QuoteLike, receivedAt: number): number {
  return receivedAt + (q.expiresMs - q.createdMs);
}

/** Whole seconds left, never below zero. */
export function secondsLeft(expiry: number, now: number): number {
  return Math.max(0, Math.ceil((expiry - now) / 1000));
}

/** What the desk can do when it can't do the size asked. */
export function roomText(side: "buy" | "sell", max: number): string {
  if (max < 1) return side === "buy" ? "The desk can't sell you any more right now." : "The desk can't buy any more from you right now.";
  const n = `${max} contract${max === 1 ? "" : "s"}`;
  return side === "buy" ? `Right now the desk can sell you up to ${n}.` : `Right now the desk can buy up to ${n} from you.`;
}

/** A market that trades by quote rather than on an order book. */
export function byQuote(m: { venue?: string }): boolean {
  return m.venue === "rfq";
}

/** An error that means the price is gone (ask for a new one), not that the trade was refused. */
export function askAgain(message: string): boolean {
  return /expired|moved since this quote|room on that side has changed|quote not found|moved to the order book/.test(message);
}
