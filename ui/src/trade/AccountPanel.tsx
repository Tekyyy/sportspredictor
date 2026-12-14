import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { useState } from "react";
import { api } from "../api/client";
import type { Me, OrderAck } from "../api/types";
import { MarketIdent, Empty } from "../components/common";
import { clock, num, pct, price, qty, rate, signedUsd, timeAgo, tone, usd } from "../lib/format";
import { authModalAtom, href, marketMapAtom, meAtom } from "../state/atoms";
import { useToast } from "../state/live";

type Tab = "positions" | "orders" | "fills" | "funding";

export function AccountPanel({ focus }: { focus?: string }) {
  const [me, setMe] = useAtom(meAtom);
  const markets = useAtomValue(marketMapAtom);
  const setAuth = useSetAtom(authModalAtom);
  const [tab, setTab] = useState<Tab>("positions");
  const [busy, setBusy] = useState<string | null>(null);
  const toast = useToast();

  if (!me) {
    return (
      <div className="card">
        <Empty title="Your positions show up here" action={<button className="btn btn-primary" onClick={() => setAuth("waitlist")}>Join the waitlist</button>}>
          New accounts start with $100,000 of play money.
        </Empty>
      </div>
    );
  }

  const close = async (sym: string) => {
    setBusy(sym);
    try {
      const r = await api<{ ack: OrderAck; me: Me }>("/api/close", { market: sym });
      setMe(r.me);
      toast({ title: `Closed ${sym}`, body: `${qty(r.ack.filled)} contracts @ ${r.ack.avgPrice ? price(r.ack.avgPrice, markets.get(sym)?.kind === "team" ? 3 : 2) : "—"}` });
    } catch (e) {
      toast({ title: `Couldn't close ${sym}`, body: (e as Error).message, tone: "down" });
    } finally {
      setBusy(null);
    }
  };
  const cancel = async (id: number) => {
    try {
      const r = await api<{ me: Me }>("/api/cancel", { orderId: id });
      setMe(r.me);
    } catch (e) {
      toast({ title: "Couldn't cancel that order", body: (e as Error).message, tone: "down" });
    }
  };
  const cancelAll = async () => {
    try {
      const r = await api<{ cancelled: number; me: Me }>("/api/cancel_all", {});
      setMe(r.me);
      toast({ title: `Cancelled ${r.cancelled} order${r.cancelled === 1 ? "" : "s"}` });
    } catch (e) {
      toast({ title: "Couldn't cancel orders", body: (e as Error).message, tone: "down" });
    }
  };

  const positions = [...me.positions].sort((a, b) => (a.market === focus ? -1 : b.market === focus ? 1 : num(b.notional) - num(a.notional)));
  const dpOf = (sym: string) => (markets.get(sym)?.kind === "team" ? 3 : 2);

  return (
    <div className="card">
      <div className="tabs" role="tablist" style={{ alignItems: "center" }}>
        <button role="tab" aria-selected={tab === "positions"} onClick={() => setTab("positions")}>Positions<span className="count">{me.positions.length}</span></button>
        <button role="tab" aria-selected={tab === "orders"} onClick={() => setTab("orders")}>Open orders<span className="count">{me.orders.length}</span></button>
        <button role="tab" aria-selected={tab === "fills"} onClick={() => setTab("fills")}>Fills</button>
        <button role="tab" aria-selected={tab === "funding"} onClick={() => setTab("funding")}>Funding</button>
        <span className="muted num" style={{ marginLeft: "auto", fontSize: 12, padding: "0 8px", whiteSpace: "nowrap" }}>
          Equity <b style={{ color: "var(--text-1)" }}>{usd(me.equity)}</b> · uPnL <b className={tone(num(me.upnl))}>{signedUsd(me.upnl)}</b> · margin {usd(me.marginUsed, 0)}
        </span>
      </div>
      <div className="tbl-wrap" style={{ maxHeight: 300 }}>
        {tab === "positions" &&
          (positions.length === 0 ? (
            <Empty title="No open positions">Pick a franchise or player and go long or short.</Empty>
          ) : (
            <table className="tbl">
              <thead>
                <tr>
                  <th>Market</th>
                  <th className="num">Size</th>
                  <th className="num">Entry</th>
                  <th className="num">Mark</th>
                  <th className="num">Liq. price</th>
                  <th className="num">Margin</th>
                  <th className="num">Unrealized PnL</th>
                  <th className="num">Funding paid</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {positions.map((p) => {
                  const m = markets.get(p.market);
                  const dp = dpOf(p.market);
                  const long = num(p.size) > 0;
                  return (
                    <tr key={p.market}>
                      <td>
                        <a href={href("trade", p.market)} style={{ textDecoration: "none" }}>
                          {m ? <MarketIdent m={m} size={26} sub={<>{long ? <span className="up">Long</span> : <span className="down">Short</span>} · {p.leverage}×</>} /> : p.market}
                        </a>
                      </td>
                      <td className={`num ${long ? "up" : "down"}`}>{long ? "+" : ""}{qty(p.size)}</td>
                      <td className="num">{price(p.entry, dp)}</td>
                      <td className="num">{price(p.mark, dp)}</td>
                      <td className="num" style={{ color: "var(--warn)" }}>{p.liqPrice ? price(p.liqPrice, dp) : "—"}</td>
                      <td className="num">{usd(p.margin)}</td>
                      <td className={`num ${tone(num(p.upnl))}`}>
                        {signedUsd(p.upnl)} <span className="dim">({pct(p.upnlPct, 1)})</span>
                      </td>
                      <td className={`num ${num(p.funding) > 0 ? "down" : num(p.funding) < 0 ? "up" : "dim"}`}>{signedUsd(-num(p.funding))}</td>
                      <td className="right">
                        <button className="btn btn-sm" onClick={() => close(p.market)} disabled={busy === p.market}>
                          {busy === p.market ? "Closing…" : "Close at market"}
                        </button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          ))}
        {tab === "orders" &&
          (me.orders.length === 0 ? (
            <Empty title="No open orders">Limit orders that haven't filled wait here.</Empty>
          ) : (
            <table className="tbl">
              <thead>
                <tr>
                  <th>Market</th>
                  <th>Side</th>
                  <th className="num">Price</th>
                  <th className="num">Filled / size</th>
                  <th className="num">Placed</th>
                  <th className="right">
                    <button className="btn btn-sm" onClick={cancelAll}>Cancel all</button>
                  </th>
                </tr>
              </thead>
              <tbody>
                {me.orders.map((o) => (
                  <tr key={o.id}>
                    <td><a href={href("trade", o.market)}>{o.market}</a></td>
                    <td className={o.side === "buy" ? "up" : "down"}>{o.side === "buy" ? "Buy" : "Sell"}</td>
                    <td className="num">{price(o.price, dpOf(o.market))}</td>
                    <td className="num">{qty(num(o.qty) - num(o.remaining))} / {qty(o.qty)}</td>
                    <td className="num dim">{timeAgo(o.ts)}</td>
                    <td className="right"><button className="btn btn-sm btn-ghost" onClick={() => cancel(o.id)}>Cancel</button></td>
                  </tr>
                ))}
              </tbody>
            </table>
          ))}
        {tab === "fills" &&
          (me.fills.length === 0 ? (
            <Empty title="No fills yet" />
          ) : (
            <table className="tbl">
              <thead>
                <tr><th>Time</th><th>Market</th><th>Side</th><th className="num">Price</th><th className="num">Size</th><th className="num">Fee</th><th className="num">Realized</th><th>Role</th></tr>
              </thead>
              <tbody>
                {me.fills.map((f, i) => (
                  <tr key={`${f.ts}-${i}`}>
                    <td className="num dim">{clock(f.ts)}</td>
                    <td>{f.market}</td>
                    <td className={f.side === "buy" ? "up" : "down"}>{f.side === "buy" ? "Buy" : "Sell"}</td>
                    <td className="num">{price(f.price, dpOf(f.market))}</td>
                    <td className="num">{qty(f.qty)}</td>
                    <td className="num dim">{usd(f.fee)}</td>
                    <td className={`num ${tone(num(f.realized))}`}>{num(f.realized) === 0 ? "—" : signedUsd(f.realized)}</td>
                    <td>{f.role === "liquidation" ? <span className="pill crit">Liquidation</span> : <span className="dim">{f.role}</span>}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          ))}
        {tab === "funding" &&
          (me.fundingPayments.length === 0 ? (
            <Empty title="No funding payments yet">Hold a position through a funding time to pay or earn funding.</Empty>
          ) : (
            <table className="tbl">
              <thead>
                <tr><th>Time</th><th>Market</th><th className="num">Position</th><th className="num">Rate</th><th className="num">You</th></tr>
              </thead>
              <tbody>
                {me.fundingPayments.map((f, i) => (
                  <tr key={`${f.ts}-${f.market}-${i}`}>
                    <td className="num dim">{clock(f.ts)}</td>
                    <td>{f.market}</td>
                    <td className="num">{qty(f.size)}</td>
                    <td className="num">{rate(f.rate)}</td>
                    <td className={`num ${num(f.amount) > 0 ? "down" : "up"}`}>{num(f.amount) > 0 ? `paid ${usd(f.amount)}` : `earned ${usd(-num(f.amount))}`}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          ))}
      </div>
    </div>
  );
}
