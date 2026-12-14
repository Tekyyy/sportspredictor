import { useAtom, useSetAtom } from "jotai";
import { useEffect, useMemo, useState, type FormEvent } from "react";
import { api } from "../api/client";
import type { MarketSummary, Me, OrderAck } from "../api/types";
import { annualized, countdown, intervalLabel, num, pct, price, qty as fmtQty, rate, usd } from "../lib/format";
import { byQuote, roomText } from "../lib/quote";
import { authModalAtom, meAtom } from "../state/atoms";
import { useToast } from "../state/live";
import { useDeskQuote } from "../state/quote";
import { ticketPriceAtom, ticketSideAtom } from "./ticket-state";

const TAKER = 0.0005;

export function OrderTicket({ market }: { market: MarketSummary }) {
  const [me, setMe] = useAtom(meAtom);
  const setAuth = useSetAtom(authModalAtom);
  const [side, setSide] = useAtom(ticketSideAtom);
  const [bookPrice, setBookPrice] = useAtom(ticketPriceAtom);
  // an RFQ market has no book: a quote from the desk, or a market order at its price
  const rfq = byQuote(market);
  const desk = useDeskQuote(market.symbol);
  const [type, setType] = useState<"market" | "limit" | "quote">(rfq ? "quote" : "market");
  const [px, setPx] = useState("");
  const [size, setSize] = useState("");
  const [reduceOnly, setReduceOnly] = useState(false);
  const [postOnly, setPostOnly] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const toast = useToast();
  const dp = market.kind === "team" ? 3 : 2;
  const mult = num(market.mult);
  const sym = market.symbol;

  const serverLev = me?.leverage[sym] ?? Math.min(me?.defaultLeverage ?? 3, market.maxLeverage);
  const [lev, setLev] = useState(serverLev);
  useEffect(() => setLev(Math.min(serverLev, market.maxLeverage)), [serverLev, sym, market.maxLeverage]);

  useEffect(() => {
    setSize("");
    setPx("");
    setError(null);
    setReduceOnly(false);
  }, [sym]);
  useEffect(() => setType(rfq ? "quote" : "market"), [sym, rfq]);

  useEffect(() => {
    if (bookPrice) {
      // a price picked from the flow only means something where orders can rest
      if (!rfq) {
        setType("limit");
        setPx(bookPrice);
      }
      setBookPrice(null);
    }
  }, [bookPrice, setBookPrice, rfq]);

  const position = me?.positions.find((p) => p.market === sym);
  const refPx = type === "limit" && num(px) > 0 ? num(px) : side === "buy" ? num(market.ask) || market.mark : num(market.bid) || market.mark;
  const contracts = Math.floor(num(size));
  const notional = contracts * refPx * mult;
  const margin = notional / lev;
  const fee = notional * TAKER;
  const free = num(me?.freeCollateral);
  const maxContracts = refPx > 0 ? Math.max(0, Math.floor((free * lev) / (refPx * mult * (1 + TAKER * lev)))) : 0;

  const sizeErr = size !== "" && contracts < 1 ? "Enter at least 1 contract." : null;
  const priceErr = type === "limit" && px !== "" && !(num(px) > 0) ? "Enter a price above zero." : null;

  const commitLeverage = async (v: number) => {
    if (!me || v === serverLev) return;
    try {
      const r = await api<{ me: Me }>("/api/leverage", { market: sym, leverage: v });
      setMe(r.me);
    } catch (e) {
      setLev(serverLev);
      toast({ title: "Leverage unchanged", body: (e as Error).message, tone: "down" });
    }
  };

  const quoteFresh = Boolean(desk.quote && desk.left > 0 && num(desk.quote.qty) === contracts);

  const take = async (s: "buy" | "sell") => {
    const r = await desk.take(s, reduceOnly);
    if (!r) return;
    setMe(r.me);
    toast({ title: `${s === "buy" ? "Bought" : "Sold"} ${fmtQty(r.ack.filled)} ${sym} @ ${price(r.ack.avgPrice, dp)}`, body: "Filled by the Franchise desk at its quote.", tone: s === "buy" ? "up" : "down" });
    setSize("");
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!me) return setAuth("waitlist");
    if (contracts < 1) return setError("Enter how many contracts to trade.");
    if (type === "quote") {
      setError(null);
      await desk.ask(contracts);
      return;
    }
    if (type === "limit" && !(num(px) > 0)) return setError("Enter a limit price.");
    setBusy(true);
    setError(null);
    try {
      const r = await api<{ ack: OrderAck; me: Me }>("/api/orders", {
        market: sym,
        side,
        type,
        qty: String(contracts),
        price: type === "limit" ? px : undefined,
        tif: "gtc",
        postOnly: type === "limit" && postOnly,
        reduceOnly,
      });
      setMe(r.me);
      const a = r.ack;
      const verb = side === "buy" ? "Bought" : "Sold";
      if (a.status === "filled" || a.status === "partial") {
        toast({
          title: `${verb} ${fmtQty(a.filled)} ${sym} @ ${price(a.avgPrice, dp)}`,
          body: a.status === "partial" ? `${fmtQty(a.remaining)} contracts are resting on the book.` : undefined,
          tone: side === "buy" ? "up" : "down",
        });
      } else if (a.status === "resting") {
        toast({ title: `Limit order placed`, body: `${side === "buy" ? "Buy" : "Sell"} ${fmtQty(a.remaining)} ${sym} @ ${price(px, dp)}` });
      } else {
        toast({ title: "Nothing filled", body: rfq ? "The desk can't take that size right now. Request a quote to see how much it can do." : "There was no liquidity inside the price band. Try a limit order." });
      }
      setSize("");
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const f = market.funding;
  const longsPay = f.predicted >= 0;
  const disabled = market.delisted && !reduceOnly;
  const sideLabel = side === "buy" ? "Long" : "Short";
  const cta = !me
    ? "Join the waitlist to trade"
    : type === "quote"
      ? desk.busy && !desk.quote
        ? "Asking the desk…"
        : quoteFresh
          ? "New quote"
          : `Request a quote for ${contracts > 0 ? fmtQty(contracts) : "…"}`
      : `${side === "buy" ? "Buy / Long" : "Sell / Short"} ${sym}`;
  const ttl = desk.quote ? Math.max(1, Math.round((desk.quote.expiresMs - desk.quote.createdMs) / 1000)) : 10;

  const pcts = useMemo(() => [0.25, 0.5, 0.75, 1], []);

  return (
    <form className="card ticket" onSubmit={submit} noValidate>
      <div className="seg seg-buy-sell" role="group" aria-label="Direction" style={{ display: "grid", gridTemplateColumns: "1fr 1fr" }}>
        <button type="button" data-side="buy" aria-pressed={side === "buy"} onClick={() => setSide("buy")} style={{ height: 34 }}>
          Long
        </button>
        <button type="button" data-side="sell" aria-pressed={side === "sell"} onClick={() => setSide("sell")} style={{ height: 34 }}>
          Short
        </button>
      </div>

      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
        <div className="seg" role="group" aria-label="Order type">
          {rfq && (
            <button type="button" aria-pressed={type === "quote"} onClick={() => setType("quote")} title="Ask the Franchise desk for a firm two-way price">
              Quote
            </button>
          )}
          <button type="button" aria-pressed={type === "market"} onClick={() => setType("market")} title={rfq ? "Trade at once at the desk's price" : undefined}>
            Market
          </button>
          {!rfq && (
            <button type="button" aria-pressed={type === "limit"} onClick={() => setType("limit")}>
              Limit
            </button>
          )}
        </div>
        {me && (
          <span className="muted" style={{ fontSize: 12 }}>
            Free <b className="num" style={{ color: "var(--text-1)" }}>{usd(free, 0)}</b>
          </span>
        )}
      </div>

      {type === "limit" && (
        <label className="field">
          <span>Limit price</span>
          <div className={`input${priceErr ? " error" : ""}`}>
            <input className="num" aria-label="Limit price" inputMode="decimal" value={px} placeholder={price(market.mark, dp)} onChange={(e) => setPx(e.target.value)} />
            <span className="suffix">${market.kind === "team" ? "B" : "M"}</span>
          </div>
          {priceErr && <span className="field-error">{priceErr}</span>}
        </label>
      )}

      <label className="field">
        <span>Size</span>
        <div className={`input${sizeErr ? " error" : ""}`}>
          <input className="num" aria-label="Size in contracts" inputMode="numeric" value={size} placeholder="0" onChange={(e) => setSize(e.target.value.replace(/[^0-9]/g, ""))} />
          <span className="suffix">contracts</span>
        </div>
        {sizeErr && <span className="field-error">{sizeErr}</span>}
      </label>
      {me && (
        <div className="pct-row">
          {pcts.map((p) => (
            <button key={p} type="button" className="btn btn-sm" onClick={() => setSize(String(Math.max(1, Math.floor(maxContracts * p))))} disabled={maxContracts < 1}>
              {p === 1 ? "Max" : `${p * 100}%`}
            </button>
          ))}
        </div>
      )}

      <div className="field">
        <span style={{ display: "flex", justifyContent: "space-between" }}>
          <span>Leverage</span>
          <b className="num" style={{ color: "var(--text-1)" }}>{lev}×</b>
        </span>
        <input
          type="range"
          min={1}
          max={market.maxLeverage}
          step={1}
          value={lev}
          aria-label="Leverage"
          onChange={(e) => setLev(parseInt(e.target.value, 10))}
          onPointerUp={() => commitLeverage(lev)}
          onKeyUp={() => commitLeverage(lev)}
          className="lev-slider"
        />
        <span className="dim" style={{ fontSize: 11.5 }}>
          Max {market.maxLeverage}× on this market · maintenance {pct(market.maintRate, 0, false)}
          {market.status !== "Active" && market.kind === "player" ? ` · capped while ${market.status.toLowerCase()}` : ""}
        </span>
      </div>

      <div style={{ display: "flex", gap: 14, flexWrap: "wrap" }}>
        <label className="check">
          <input type="checkbox" checked={reduceOnly} onChange={(e) => setReduceOnly(e.target.checked)} /> Reduce only
        </label>
        {type === "limit" && (
          <label className="check">
            <input type="checkbox" checked={postOnly} onChange={(e) => setPostOnly(e.target.checked)} /> Post only
          </label>
        )}
      </div>

      <dl className="ticket-sum">
        <div><dt>Notional</dt><dd className="num">{usd(notional)}</dd></div>
        <div><dt>Margin at {lev}×</dt><dd className="num">{usd(margin)}</dd></div>
        <div><dt>Est. taker fee</dt><dd className="num">{usd(fee)}</dd></div>
        <div>
          <dt>Funding · {intervalLabel(f.intervalSecs)}</dt>
          <dd className={`num ${longsPay === (side === "buy") ? "down" : "up"}`} title={`${pct(annualized(f.predicted, f.intervalSecs), 1)} annualised`}>
            {side === "buy" ? (longsPay ? "you pay " : "you earn ") : longsPay ? "you earn " : "you pay "}
            {rate(Math.abs(f.predicted))}
          </dd>
        </div>
        <div><dt>Next funding</dt><dd className="num">{countdown(f.nextTs)}</dd></div>
      </dl>

      {position && (
        <div className="muted" style={{ fontSize: 12 }}>
          Your position: <b className={`num ${num(position.size) > 0 ? "up" : "down"}`}>{num(position.size) > 0 ? "+" : ""}{fmtQty(position.size)}</b> @ {price(position.entry, dp)}
        </div>
      )}

      {type === "quote" && desk.quote && (
        <div className="rfq-card" aria-live="polite">
          <div className="rfq-head">
            <span>
              Desk quote · <b className="num">{fmtQty(desk.quote.qty)}</b> contracts
            </span>
            <span className={`num${desk.left <= 3 ? " down" : " dim"}`}>{desk.left > 0 ? `${desk.left}s` : "expired"}</span>
          </div>
          <div className="rfq-timer" aria-hidden="true">
            <i style={{ transform: `scaleX(${desk.left / ttl})` }} />
          </div>
          <div className="rfq-sides">
            {(["sell", "buy"] as const).map((s) => {
              const p = s === "buy" ? desk.quote!.ask : desk.quote!.bid;
              const max = num(s === "buy" ? desk.quote!.maxBuyQty : desk.quote!.maxSellQty);
              const live = quoteFresh && p !== null;
              return (
                <div key={s} className={`rfq-side ${s}`}>
                  <span className="dim">{s === "buy" ? "Ask · you buy" : "Bid · you sell"}</span>
                  <b className={`num ${s === "buy" ? "down" : "up"}`}>{p !== null ? price(p, dp) : "—"}</b>
                  {p !== null ? (
                    <button type="button" className={`btn btn-sm ${s === "buy" ? "btn-buy" : "btn-sell"}`} disabled={!live || desk.busy} onClick={() => take(s)}>
                      {s === "buy" ? "Buy" : "Sell"} {fmtQty(desk.quote!.qty)}
                    </button>
                  ) : (
                    <span className="dim rfq-room">{roomText(s, max)}</span>
                  )}
                </div>
              );
            })}
          </div>
          {!quoteFresh && <span className="dim" style={{ fontSize: 12 }}>{desk.left === 0 ? "This quote ran out." : "The size changed."} Request a new one.</span>}
        </div>
      )}

      {(error || (type === "quote" && desk.error)) && (
        <div className="notice" role="alert">
          {error ?? desk.error}
        </div>
      )}

      <button
        className={`btn btn-lg ${!me || type === "quote" ? "btn-primary" : side === "buy" ? "btn-buy" : "btn-sell"}`}
        type="submit"
        disabled={busy || disabled || (type === "quote" && desk.busy)}
      >
        {busy ? "Sending…" : cta}
      </button>
      {rfq && me && !disabled && <span className="dim" style={{ fontSize: 11.5, textAlign: "center" }}>This market trades by quote: the Franchise desk prices every trade.</span>}
      {disabled && <span className="dim" style={{ fontSize: 12 }}>This market is delisted — only closing orders are accepted.</span>}
      {me && !disabled && <span className="dim" style={{ fontSize: 11.5, textAlign: "center" }}>{sideLabel} profits if the {market.kind === "team" ? (market.league === "spain" ? "club valuation" : "franchise valuation") : market.league === "spain" ? "player's transfer value" : "player's market value"} {side === "buy" ? "rises" : "falls"}.</span>}
    </form>
  );
}
