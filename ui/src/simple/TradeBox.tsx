import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { useEffect, useState, type FormEvent } from "react";
import { api } from "../api/client";
import type { MarketSummary, Me, OrderAck } from "../api/types";
import { num, price, unit, usd, valuation } from "../lib/format";
import { byQuote, quoteSide, roomText } from "../lib/quote";
import { authModalAtom, meAtom, tokenAtom } from "../state/atoms";
import { useToast } from "../state/live";
import { useDeskQuote } from "../state/quote";
import { closeOutPrice, hourlyFunding, leverageSteps, sizeFromAmount } from "./calc";
import { holdingCost, useShortName } from "./parts";
import { contractsLabel, orderResult } from "./results";

const TAKER = 0.0005;
const QUICK = [500, 1000, 5000];

type Dir = "up" | "down";


export function TradeBox({ m }: { m: MarketSummary }) {
  const [me, setMe] = useAtom(meAtom);
  const token = useAtomValue(tokenAtom);
  const setAuth = useSetAtom(authModalAtom);
  const toast = useToast();
  const short = useShortName()(m);
  const sym = m.symbol;
  // most player markets trade by quote: the desk prices the size, you confirm in seconds
  const rfq = byQuote(m);
  const desk = useDeskQuote(sym);

  const serverLev = Math.min(me?.leverage[sym] ?? Math.min(me?.defaultLeverage ?? 3, m.maxLeverage), m.maxLeverage);
  const [dir, setDir] = useState<Dir>("up");
  const [amount, setAmount] = useState("");
  const [lev, setLev] = useState(serverLev);
  const [ownPrice, setOwnPrice] = useState(false);
  const [limit, setLimit] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => setLev(serverLev), [serverLev, sym]);
  useEffect(() => {
    setAmount("");
    setLimit("");
    setOwnPrice(false);
    setError(null);
  }, [sym]);

  const steps = [...new Set([...leverageSteps(m.maxLeverage), serverLev])].sort((a, b) => a - b);
  const mult = num(m.mult);
  const side = dir === "up" ? "buy" : "sell";
  const limitPx = num(limit);
  const bookPx = side === "buy" ? num(m.ask) : num(m.bid);
  const quoted = rfq && desk.quote ? quoteSide(desk.quote, side) : null;
  // a live quote prices the summary below; the desk's standing price sizes the amount
  const refPx = ownPrice && limitPx > 0 ? limitPx : bookPx || m.mark;
  const amt = num(amount);
  const sizing = sizeFromAmount(amt, lev, refPx, mult);
  const n = sizing.contracts;
  const quoteLive = Boolean(desk.quote && desk.left > 0 && num(desk.quote.qty) === n);
  const canTake = quoteLive && quoted !== null && quoted.price !== null;

  const position = me?.positions.find((p) => p.market === sym);
  const current = num(position?.size);
  const newSize = current + (dir === "up" ? n : -n);
  const fee = sizing.exposure * TAKER;
  const added = Math.max(0, Math.abs(newSize) - Math.abs(current));
  const needed = (added * refPx * mult) / lev + fee;
  const free = num(me?.freeCollateral);
  const closeOut =
    me && n > 0
      ? closeOutPrice({ equity: num(me.equity), maintenance: num(me.maintenance), mark: m.mark, mult, maintRate: m.maintRate, currentSize: current, newSize, fee })
      : null;
  const perHour = hourlyFunding(dir === "up" ? n : -n, m.mark, mult, m.funding.predicted, m.funding.intervalSecs);

  // what stops the trade, said under the amount
  let problem: string | null = null;
  if (amount !== "" && n === 0) problem = `One contract needs at least ${usd(Math.ceil(sizing.minAmount), 0)} at ${lev}×.`;
  else if (me && n > 0 && needed > free) problem = `You have ${usd(free)} available.`;
  const priceMissing = ownPrice && !(limitPx > 0);

  const signedIn = Boolean(token);
  const ready = signedIn && me && n > 0 && !problem && !priceMissing && !busy && !desk.busy;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!signedIn) return setAuth("waitlist");
    if (!ready || !me) return;
    setBusy(true);
    setError(null);
    try {
      if (lev !== serverLev) {
        const r = await api<{ me: Me }>("/api/leverage", { market: sym, leverage: lev });
        setMe(r.me);
      }
      if (rfq) {
        // first a price for this size, then the trade at that price
        if (!canTake) {
          await desk.ask(n);
          return;
        }
        const r = await desk.take(side);
        if (r) {
          setMe(r.me);
          toast(orderResult(r.ack, { type: "market", dir, requested: n, current, name: m.name, limitText: "" }));
          setAmount("");
        }
        return;
      }
      const r = await api<{ ack: OrderAck; me: Me }>("/api/orders", {
        market: sym,
        side,
        type: ownPrice ? "limit" : "market",
        qty: String(n),
        price: ownPrice ? limit : undefined,
        tif: "gtc",
        postOnly: false,
        reduceOnly: false,
      });
      setMe(r.me);
      toast(orderResult(r.ack, { type: ownPrice ? "limit" : "market", dir, requested: n, current, name: m.name, limitText: valuation(m, limitPx) }));
      setAmount("");
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const going = dir === "up" ? "long" : "short";
  // a firm price is shown to its last step, not rounded like the headline price
  const exact = (v: number) => `$${price(v, m.priceDp)}${unit(m)}`;
  const cta = !signedIn
    ? "Join the waitlist to trade"
    : rfq
      ? desk.busy || busy
        ? canTake
          ? "Placing your trade…"
          : "Getting a price…"
        : canTake
          ? `Confirm: go ${going} at ${exact(quoted!.price!)}`
          : desk.quote && desk.left === 0
            ? "Get a new price"
            : "Get a price"
      : busy
        ? "Placing your order…"
        : `Go ${going} on ${short}`;
  const ttl = desk.quote ? Math.max(1, Math.round((desk.quote.expiresMs - desk.quote.createdMs) / 1000)) : 10;
  const shownError = error ?? (rfq ? desk.error : null);
  const move = sizing.exposure * 0.01;

  return (
    <form className="s-card s-trade" onSubmit={submit} noValidate aria-label={`Trade ${m.name}`}>
      <div className="s-trade__dir" role="group" aria-label="Direction">
        <button type="button" className="up" aria-pressed={dir === "up"} onClick={() => setDir("up")}>
          Long
        </button>
        <button type="button" className="down" aria-pressed={dir === "down"} onClick={() => setDir("down")}>
          Short
        </button>
      </div>

      <div className="s-field">
        <label htmlFor="s-amount">Amount</label>
        <div className="s-money">
          <span aria-hidden="true">$</span>
          <input
            id="s-amount"
            inputMode="numeric"
            autoComplete="off"
            value={amount}
            onChange={(e) => {
              setAmount(e.target.value.replace(/\D/g, "").slice(0, 9));
              setError(null);
              desk.clear();
            }}
            placeholder="0"
            aria-describedby="s-amount-note"
            aria-invalid={problem ? true : undefined}
          />
        </div>
        <div className="s-quick">
          {QUICK.map((v) => (
            <button
              key={v}
              type="button"
              onClick={() => {
                setAmount(String(v));
                desk.clear();
              }}
            >
              {usd(v, 0)}
            </button>
          ))}
        </div>
        <p id="s-amount-note" className={`s-note${problem ? " s-note--bad" : ""}`}>
          {problem ?? (me ? `${usd(free)} available` : " ")}
        </p>
      </div>

      <div className="s-field">
        <span className="s-label" id="s-lev-label">
          Leverage
        </span>
        <div className="s-steps-row" role="group" aria-labelledby="s-lev-label">
          {steps.map((s) => (
            <button key={s} type="button" aria-pressed={lev === s} onClick={() => setLev(s)}>
              {s}×
            </button>
          ))}
        </div>
        <p className="s-note">{lev === 1 ? "No leverage: a 1% move is 1% of what you put in." : `At ${lev}×, a 1% move changes your result by ${lev}%.`}</p>
      </div>

      {rfq ? (
        <div className="s-quote" aria-live="polite">
          {!desk.quote ? (
            <p className="s-note">Priced by the Franchise desk. Get a price for your size, then confirm it before it runs out.</p>
          ) : !quoteLive ? (
            <p className="s-note">{desk.left === 0 ? "That price ran out. Get a new one." : "Your amount changed. Get a price for the new size."}</p>
          ) : quoted && quoted.price === null ? (
            <p className="s-note s-note--bad">{roomText(side, quoted.max)} Lower the amount and get a new price.</p>
          ) : (
            <>
              <p className="s-quote__line">
                <b>
                  {dir === "up" ? "Long" : "Short"} {contractsLabel(n)} at {exact(quoted!.price!)}
                </b>
                <span className="s-muted">{desk.left} s</span>
              </p>
              <div className="s-quote__timer" aria-hidden="true">
                <i style={{ transform: `scaleX(${desk.left / ttl})` }} />
              </div>
              <p className="s-note">A firm price from the Franchise desk for this size.</p>
            </>
          )}
        </div>
      ) : ownPrice ? (
        <div className="s-field">
          <label htmlFor="s-limit">Your price, in ${unit(m)}</label>
          <div className="s-money">
            <span aria-hidden="true">$</span>
            <input
              id="s-limit"
              inputMode="decimal"
              autoComplete="off"
              value={limit}
              onChange={(e) => setLimit(e.target.value.replace(/[^\d.]/g, "").replace(/(\..*)\./g, "$1"))}
              placeholder={m.mark.toFixed(m.kind === "team" ? 3 : 2)}
            />
            <span className="s-money__unit" aria-hidden="true">
              {unit(m)}
            </span>
          </div>
          <p className="s-note">
            Your order waits until the price reaches it.{" "}
            <button type="button" className="s-textbtn" onClick={() => { setOwnPrice(false); setLimit(""); }}>
              Use the current price
            </button>
          </p>
        </div>
      ) : (
        <button type="button" className="s-textbtn s-trade__own" onClick={() => setOwnPrice(true)}>
          Set my own price
        </button>
      )}

      <dl className="s-facts s-trade__sum">
        <div>
          <dt>You get</dt>
          <dd>{n > 0 ? `${contractsLabel(n)}, worth ${usd(sizing.exposure)}` : "—"}</dd>
        </div>
        <div>
          <dt>If it moves 1%</dt>
          <dd>{n > 0 ? `±${usd(move)}` : "—"}</dd>
        </div>
        <div>
          <dt>{newSize < 0 ? "Closed out if it rises to" : "Closed out if it falls to"}</dt>
          <dd>{n === 0 || !me ? "—" : closeOut ? valuation(m, closeOut) : newSize === 0 ? "This closes what you hold" : "No close-out price at this size"}</dd>
        </div>
        <div>
          <dt>Holding cost</dt>
          <dd>{n > 0 ? holdingCost(perHour) : "—"}</dd>
        </div>
        <div>
          <dt>Fee</dt>
          <dd>{n > 0 ? usd(fee) : "—"}</dd>
        </div>
      </dl>

      <button type="submit" className="s-btn s-btn--primary s-btn--lg s-btn--block" disabled={signedIn && !ready}>
        {cta}
      </button>
      {shownError && (
        <p className="s-note s-note--bad" role="alert">
          {shownError}
        </p>
      )}
    </form>
  );
}

/** A removed market: nothing new can open, what is held can still be closed. */
export function ClosedBox({ m, onClose, busy, holding }: { m: MarketSummary; onClose: () => void; busy: boolean; holding: boolean }) {
  return (
    <div className="s-card s-trade">
      <h2 className="s-trade__title">{m.name} has been removed</h2>
      <p className="s-muted">New trades are closed on this market. {holding ? "You can still close what you hold." : "You don't hold anything here."}</p>
      {holding && (
        <button type="button" className="s-btn s-btn--primary s-btn--lg s-btn--block" onClick={onClose} disabled={busy}>
          {busy ? "Closing…" : "Close what I hold"}
        </button>
      )}
    </div>
  );
}
