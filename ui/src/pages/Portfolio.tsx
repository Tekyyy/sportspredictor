import { useAtomValue, useSetAtom } from "jotai";
import { useMemo } from "react";
import { Empty, MarketIdent, SectionHead } from "../components/common";
import { compactUsd, num, pct, signedUsd, tone, usd } from "../lib/format";
import { authModalAtom, href, marketMapAtom, meAtom, tokenAtom } from "../state/atoms";
import { AccountPanel } from "../trade/AccountPanel";

/** Your account in one place: what it is worth, where the margin sits, and every
 *  position, order, fill and funding payment (the terminal's own tables, with their actions). */
export function PortfolioPage() {
  const me = useAtomValue(meAtom);
  const markets = useAtomValue(marketMapAtom);
  const setAuth = useSetAtom(authModalAtom);
  const token = useAtomValue(tokenAtom);

  const view = useMemo(() => {
    if (!me) return null;
    const rows = me.positions
      .map((p) => {
        const notional = Math.abs(num(p.notional));
        return { p, notional, long: num(p.size) > 0, m: markets.get(p.market) };
      })
      .sort((a, b) => b.notional - a.notional);
    const gross = rows.reduce((s, r) => s + r.notional, 0);
    const net = rows.reduce((s, r) => s + (r.long ? r.notional : -r.notional), 0);
    const teams = rows.filter((r) => r.p.kind === "team").reduce((s, r) => s + r.notional, 0);
    const realized = me.fills.reduce((s, f) => s + num(f.realized), 0);
    const fees = me.fills.reduce((s, f) => s + num(f.fee), 0);
    const funding = me.fundingPayments.reduce((s, f) => s + num(f.amount), 0); // positive = paid
    return { rows, gross, net, teams, players: gross - teams, realized, fees, funding };
  }, [me, markets]);

  if ((!me || !view) && token) {
    // signed in, account still loading: hold the shape instead of flashing the sign-in card
    return (
      <div className="page dash" aria-busy="true">
        <div className="skeleton" style={{ height: 150, maxWidth: 520 }} />
        <div className="skeleton" style={{ height: 96 }} />
        <div className="skeleton" style={{ height: 280 }} />
      </div>
    );
  }

  if (!me || !view) {
    return (
      <div className="page">
        <div className="page-head">
          <div>
            <h1>Portfolio</h1>
            <p>Your equity, your open positions and every fill and funding payment, in one place.</p>
          </div>
        </div>
        <div className="card">
          <Empty
            title="Your portfolio shows up here"
            action={<button className="btn btn-primary" onClick={() => setAuth("waitlist")}>Join the waitlist</button>}
          >
            Accounts open by invitation, each with $100,000 in play money.
          </Empty>
        </div>
      </div>
    );
  }

  const pnl = num(me.pnl);
  const deposits = Math.max(1, num(me.deposits));
  const marginUsed = num(me.marginUsed);
  const equity = num(me.equity);
  const first = view.rows[0]?.p.market ?? "KC";

  return (
    <div className="page dash">
      <section className="pf-head">
        <div>
          <span className="eyebrow">{me.account.username} · account since {new Date(me.account.createdTs * 1000).toLocaleDateString(undefined, { month: "short", year: "numeric" })}</span>
          <h1>Portfolio</h1>
          <div className="pf-equity">
            <b className="num">{usd(me.equity)}</b>
            <span className={`num ${tone(pnl)}`}>{signedUsd(pnl)} ({pct(pnl / deposits)}) all-time</span>
          </div>
        </div>
        <div className="dash-actions">
          <a className="btn btn-primary btn-lg" href={href("trade", first)}>
            Start trading
            <svg className="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8h9M8.5 4.5 12 8l-3.5 3.5" /></svg>
          </a>
        </div>
      </section>

      <div className="dash-stats">
        <div className="dash-stat"><span>Unrealized PnL</span><b className={`num ${tone(num(me.upnl))}`}>{signedUsd(me.upnl)}</b><small>{me.positions.length} open position{me.positions.length === 1 ? "" : "s"}</small></div>
        <div className="dash-stat"><span>Realized PnL</span><b className={`num ${tone(view.realized)}`}>{signedUsd(view.realized)}</b><small>Last {me.fills.length} fills · fees {usd(view.fees)}</small></div>
        <div className="dash-stat"><span>Funding</span><b className={`num ${tone(-view.funding)}`}>{signedUsd(-view.funding)}</b><small>{view.funding > 0 ? "Paid" : "Earned"} over {me.fundingPayments.length} payments</small></div>
        <div className="dash-stat"><span>Free collateral</span><b className="num">{usd(me.freeCollateral, 0)}</b><small>Margin in use {usd(marginUsed, 0)}</small></div>
        <div className="dash-stat"><span>Account leverage</span><b className="num">{me.accountLeverage.toFixed(2)}×</b><small>Gross notional {compactUsd(me.grossNotional)}</small></div>
        <div className="dash-stat"><span>Margin used</span><b className="num">{pct(marginUsed / Math.max(1, equity), 1, false)}</b><small>Maintenance {usd(me.maintenance, 0)}</small></div>
      </div>

      <section className="dash-sec">
        <SectionHead
          title="Exposure."
          note={view.rows.length ? `${compactUsd(view.gross)} gross, net ${view.net >= 0 ? "long" : "short"} ${compactUsd(Math.abs(view.net))}.` : "Nothing open yet."}
        />
        {view.rows.length === 0 ? (
          <div className="card">
            <Empty title="No open positions" action={<a className="btn btn-primary" href={href("trade", "KC")}>Make your first trade</a>}>
              Franchises move slower and allow 10× leverage, so they make a good first trade.
            </Empty>
          </div>
        ) : (
          <div className="card pf-exposure">
            <div className="pf-split" aria-label="Exposure by kind">
              <span style={{ width: `${(view.teams / view.gross) * 100}%` }} className="pf-split-teams" />
              <span style={{ width: `${(view.players / view.gross) * 100}%` }} className="pf-split-players" />
            </div>
            <div className="pf-split-legend">
              <span><i className="pf-split-teams" /> Franchises {compactUsd(view.teams)} · {pct(view.teams / view.gross, 0, false)}</span>
              <span><i className="pf-split-players" /> Players {compactUsd(view.players)} · {pct(view.players / view.gross, 0, false)}</span>
            </div>
            <div className="pf-rows">
              {view.rows.map(({ p, notional, long, m }) => (
                <a key={p.market} href={href("trade", p.market, m?.league ?? "pro")} className="pf-row">
                  {m ? <MarketIdent m={m} size={28} sub={`${long ? "Long" : "Short"} ${Math.abs(num(p.size))} · ${p.leverage}×${m.league === "college" ? " · College" : m.league === "spain" ? " · La Liga" : ""}`} /> : <b>{p.market}</b>}
                  <span className="pf-bar" aria-hidden="true">
                    <i className={long ? "up" : "down"} style={{ width: `${Math.max(2, (notional / view.gross) * 100)}%` }} />
                  </span>
                  <span className="pf-row-end">
                    <b className="num">{compactUsd(notional)}</b>
                    <small className={`num ${tone(num(p.upnl))}`}>{signedUsd(p.upnl)}</small>
                  </span>
                </a>
              ))}
            </div>
          </div>
        )}
      </section>

      <section className="dash-sec">
        <SectionHead title="Positions and history." note="Close positions, cancel orders, and every fill and funding payment." />
        <AccountPanel />
      </section>
    </div>
  );
}
