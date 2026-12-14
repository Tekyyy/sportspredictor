import { useCallback, useEffect, useState } from "react";
import { api } from "../api/client";
import type { Me, OrderAck, Quote } from "../api/types";
import { askAgain, localExpiry, secondsLeft } from "../lib/quote";

export interface DeskQuote {
  quote: (Quote & { expiry: number }) | null;
  /** whole seconds left on the quote */
  left: number;
  busy: boolean;
  error: string | null;
  /** ask the desk for a price for `qty` contracts */
  ask: (qty: number) => Promise<void>;
  /** take the quote on one side; resolves with the fill and the account, or null if it failed */
  take: (side: "buy" | "sell", reduceOnly?: boolean) => Promise<{ ack: OrderAck; me: Me } | null>;
  clear: () => void;
}

/** One market's quote from the desk, with its countdown. A new market starts clean. */
export function useDeskQuote(sym: string): DeskQuote {
  const [quote, setQuote] = useState<DeskQuote["quote"]>(null);
  const [now, setNow] = useState(() => Date.now());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setQuote(null);
    setError(null);
  }, [sym]);
  useEffect(() => {
    if (!quote) return;
    setNow(Date.now());
    const id = window.setInterval(() => setNow(Date.now()), 250);
    return () => window.clearInterval(id);
  }, [quote]);

  const ask = useCallback(
    async (qty: number) => {
      setBusy(true);
      setError(null);
      try {
        const r = await api<{ quote: Quote }>("/api/rfq", { market: sym, qty: String(qty) });
        setQuote({ ...r.quote, expiry: localExpiry(r.quote, Date.now()) });
      } catch (e) {
        setQuote(null);
        setError((e as Error).message);
      } finally {
        setBusy(false);
      }
    },
    [sym],
  );

  const take = useCallback(
    async (side: "buy" | "sell", reduceOnly = false) => {
      if (!quote) return null;
      setBusy(true);
      setError(null);
      try {
        const r = await api<{ ack: OrderAck; me: Me }>("/api/rfq/accept", { quoteId: quote.id, side, reduceOnly });
        setQuote(null);
        return r;
      } catch (e) {
        const msg = (e as Error).message;
        if (askAgain(msg)) setQuote(null);
        setError(msg);
        return null;
      } finally {
        setBusy(false);
      }
    },
    [quote],
  );

  const clear = useCallback(() => {
    setQuote(null);
    setError(null);
  }, []);

  return { quote, left: quote ? secondsLeft(quote.expiry, now) : 0, busy, error, ask, take, clear };
}
