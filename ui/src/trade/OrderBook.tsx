import { useAtomValue, useSetAtom } from "jotai";
import { memo, useMemo, useState } from "react";
import type { BookView, FlowEvent, MarketSummary } from "../api/types";
import { num, price, qty, usd } from "../lib/format";
import { byQuote } from "../lib/quote";
import { bookAtom, flowAtom, flowRateAtom } from "../state/atoms";
import { ticketPriceAtom } from "./ticket-state";

const LEVELS = 8;
/** price grouping, in ticks (Hyperliquid's aggregation) */
const GROUPS = [1, 5, 10, 50] as const;

/** Merge levels into buckets of `step`: bids round down, asks round up, sizes add. */
function grouped(levels: [string, string][], step: number, side: "bid" | "ask"): { p: number; q: number }[] {
  const out = new Map<number, number>();
  for (const [ps, qs] of levels) {
    const k = side === "bid" ? Math.floor(num(ps) / step + 1e-9) : Math.ceil(num(ps) / step - 1e-9);
    out.set(k, (out.get(k) ?? 0) + num(qs));
  }
  return [...out.entries()].sort((a, b) => (side === "bid" ? b[0] - a[0] : a[0] - b[0])).map(([k, q]) => ({ p: k * step, q }));
}
const FLOW_ROWS = 40;
type FlowFilter = "all" | "fills" | "masters";

/** Time of day to the millisecond: the flow arrives faster than a second can show. */
function stamp(tsMs: number): string {
  const d = new Date(tsMs);
  const p = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}

const KIND_LABEL: Record<FlowEvent["kind"], [string, string]> = {
  add: ["+ bid", "+ ask"],
  cancel: ["× bid", "× ask"],
  fill: ["buy", "sell"],
};

const FlowRow = memo(function FlowRow({ e, dp, onPick }: { e: FlowEvent; dp: number; onPick: (p: string) => void }) {
  const buy = e.side === "buy";
  return (
    <button className={`flow-row k-${e.kind} ${buy ? "s-buy" : "s-sell"}`} onClick={() => onPick(num(e.price).toFixed(dp))} title="Use this price in the ticket">
      <span className="num flow-t">{stamp(e.tsMs)}</span>
      <span className="flow-k">{KIND_LABEL[e.kind][buy ? 0 : 1]}</span>
      <span className="num right flow-p">{price(e.price, dp)}</span>
      <span className="num right">{qty(e.qty)}</span>
      <span className={`flow-src src-${e.src}`}>{e.src}</span>
    </button>
  );
});

/** The book as one live pane under the chart: bids and asks (best first, side by side), each
 *  row a fixed slot whose depth bar slides to the new cumulative size every frame, and the order flow itself, every order that rests,
 *  leaves or fills, to the millisecond, as it hits. Clicking a level or an event puts its
 *  price in the ticket. */
export function OrderBook({ market }: { market: MarketSummary }) {
  const book = useAtomValue(bookAtom);
  const flow = useAtomValue(flowAtom);
  const rate = useAtomValue(flowRateAtom);
  const setTicketPrice = useSetAtom(ticketPriceAtom);
  const [paused, setPaused] = useState<FlowEvent[] | null>(null);
  const [filter, setFilter] = useState<FlowFilter>("all");
  const [group, setGroup] = useState<(typeof GROUPS)[number]>(1);
  const dp = market.kind === "team" ? 3 : 2;
  const tick = num(market.tick) || 10 ** -dp;
  const step = tick * group;
  const live = book && book.market === market.symbol ? book : null;
  const rfq = byQuote(market);

  const { asks, bids, maxCum, spread } = useMemo(() => {
    if (!live) return { asks: [], bids: [], maxCum: 1, spread: null as number | null };
    let cum = 0;
    const b = grouped(live.bids, step, "bid").slice(0, LEVELS).map((l) => {
      cum += l.q;
      return { ...l, cum };
    });
    cum = 0;
    const a = grouped(live.asks, step, "ask").slice(0, LEVELS).map((l) => {
      cum += l.q;
      return { ...l, cum };
    });
    const maxCum = Math.max(b[b.length - 1]?.cum ?? 1, a[a.length - 1]?.cum ?? 1);
    const spread = a[0] && b[0] ? a[0].p - b[0].p : null;
    return { asks: a, bids: b, maxCum, spread };
  }, [live, step]);

  const shown = useMemo(() => {
    const src = paused ?? flow;
    const f = filter === "fills" ? src.filter((e) => e.kind === "fill") : filter === "masters" ? src.filter((e) => e.src === "master") : src;
    return f.slice(0, FLOW_ROWS);
  }, [paused, flow, filter]);
  const waiting = paused ? flow.filter((e) => e.seq > (paused[0]?.seq ?? 0)).length : 0;

  // rows are slots keyed by their place in the book (best, second best…), so a row stays
  // mounted while its price and size change and its bar animates between widths
  const level = (side: "bid" | "ask", l: { p: number; q: number; cum: number }, i: number) => {
    return (
      <button
        key={`${side}${i}`}
        className={`book-row ${side}`}
        onClick={() => setTicketPrice(l.p.toFixed(dp))}
        title={`${qty(l.cum)} contracts to here · use this price in the ticket`}
      >
        <i style={{ transform: `scaleX(${l.cum / maxCum})` }} />
        <span className={`num ${side === "bid" ? "up" : "down"}`}>{price(l.p, dp)}</span>
        <span className="num right">{qty(l.q)}</span>
      </button>
    );
  };

  return (
    <div className="card book">
      <div className="book-top">
        <b>{rfq ? "Desk quote" : "Order book"}</b>
        <span className={`book-live${paused ? " is-paused" : ""}`} title="Orders, cancels and fills per second">
          <i />
          {paused ? "Paused" : `Live · ${rate.toFixed(0)}/s`}
        </span>
        {!rfq && (
          <div className="seg book-group" role="group" aria-label="Group prices by">
            {GROUPS.map((g) => (
              <button key={g} aria-pressed={group === g} onClick={() => setGroup(g)} title={`Group levels into ${(tick * g).toFixed(dp)} steps`}>
                {(tick * g).toFixed(dp)}
              </button>
            ))}
          </div>
        )}
        {live && !rfq && (
          <span className="num book-spread">
            {price(live.mark, dp)} <span className="dim">mark · spread {spread !== null ? `${price(spread, dp)} · ${((spread / live.mark) * 10000).toFixed(1)} bps` : "—"}</span>
          </span>
        )}
      </div>
      {!live ? (
        <div className="empty">Loading the book…</div>
      ) : (
        <div className="book-cols">
          {rfq ? (
            <DeskPane market={market} live={live} dp={dp} />
          ) : (
            <>
              <div className="book-col" aria-label="Bids">
                <div className="book-row book-head"><span>Bid</span><span className="right">Size</span></div>
                {bids.map((l, i) => level("bid", l, i))}
              </div>
              <div className="book-col" aria-label="Asks">
                <div className="book-row book-head"><span>Ask</span><span className="right">Size</span></div>
                {asks.map((l, i) => level("ask", l, i))}
              </div>
            </>
          )}
          <div className="book-col flow" aria-label="Live order flow">
            <div className="flow-bar">
              <div className="seg flow-filter" role="group" aria-label="Show">
                {(["all", "fills", "masters"] as const).map((f) => (
                  <button key={f} aria-pressed={filter === f} onClick={() => setFilter(f)}>{f === "all" ? "All" : f === "fills" ? "Fills" : "Masters"}</button>
                ))}
              </div>
              <button className="btn btn-sm btn-ghost flow-pause" onClick={() => setPaused((p) => (p ? null : flow))} aria-pressed={!!paused}>
                {paused ? `Resume${waiting ? ` · ${waiting} new` : ""}` : "Pause"}
              </button>
            </div>
            <div className="flow-list" aria-live="off">
              {shown.length === 0 && <div className="book-row dim"><span>Waiting for orders…</span></div>}
              {shown.map((e) => (
                <FlowRow key={e.seq} e={e} dp={dp} onPick={setTicketPrice} />
              ))}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/** An RFQ market's book pane: the desk's standing two-way price where the levels would be. */
function DeskPane({ market, live, dp }: { market: MarketSummary; live: BookView; dp: number }) {
  const q = live.deskQuote;
  const bid = q?.bid ?? num(market.bid);
  const ask = q?.ask ?? num(market.ask);
  const spread = bid > 0 && ask > 0 ? ask - bid : null;
  return (
    <div className="desk-pane" style={{ gridColumn: "span 2" }} aria-label="The desk's price">
      <div className="desk-px">
        <div>
          <span className="dim">Desk bid · you sell</span>
          <b className="num up">{bid > 0 ? price(bid, dp) : "—"}</b>
        </div>
        <div>
          <span className="dim">Desk ask · you buy</span>
          <b className="num down">{ask > 0 ? price(ask, dp) : "—"}</b>
        </div>
      </div>
      <p>This market trades by quote: request one in the ticket and the Franchise desk gives a firm price for your size, good for a few seconds.</p>
      <p className="dim num">
        {spread !== null && live.mark > 0 ? `Spread ${price(spread, dp)} · ${((spread / live.mark) * 10000).toFixed(1)} bps for a standard size` : "Waiting for the desk's price…"}
        {q && q.depthUsd > 0 ? ` · room for about ${usd(q.depthUsd, 0)} a side` : ""}
      </p>
    </div>
  );
}
