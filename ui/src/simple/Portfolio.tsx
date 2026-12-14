import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { useMemo } from "react";
import { api } from "../api/client";
import { num, pct, signedUsd, timeAgo, tone, usd, valuation } from "../lib/format";
import { authModalAtom, marketMapAtom, meAtom, tokenAtom } from "../state/atoms";
import { activity } from "./activity";
import { PositionCard } from "./parts";
import { simpleHref, tradeHref } from "./route";
import { Orders } from "./TradePage";

function SignedOut() {
  const setAuth = useSetAtom(authModalAtom);
  return (
    <div className="s-page">
      <h1 className="s-h1">Portfolio</h1>
      <p className="s-lede">Your balance, what you hold and everything you've done, in one place. Join the waitlist to get an account.</p>
      <div className="s-actions">
        <button type="button" className="s-btn s-btn--primary s-btn--lg" onClick={() => setAuth("waitlist")}>
          Join the waitlist
        </button>
        <a className="s-btn s-btn--tonal s-btn--lg" href={simpleHref("dashboard")}>
          See the League board
        </a>
      </div>
    </div>
  );
}

export function Portfolio() {
  const me = useAtomValue(meAtom);
  const [token, setToken] = useAtom(tokenAtom);
  const markets = useAtomValue(marketMapAtom);

  const view = useMemo(() => {
    if (!me) return null;
    const closed = me.fills.reduce((s, f) => s + num(f.realized), 0);
    const paid = me.fundingPayments.reduce((s, f) => s + num(f.amount), 0); // positive = paid
    const name = (sym: string) => markets.get(sym)?.name ?? sym;
    const price = (sym: string, v: string) => {
      const m = markets.get(sym);
      return m ? valuation(m, num(v)) : v;
    };
    return { closed, paid, rows: activity(me.fills, me.fundingPayments, name, price) };
  }, [me, markets]);

  if (!token) return <SignedOut />;
  if (!me || !view) {
    return (
      <div className="s-page" aria-busy="true">
        <span className="s-skel" style={{ width: 200, height: 44 }} />
        <span className="s-skel" style={{ width: "100%", height: 120, marginTop: 24 }} />
      </div>
    );
  }

  const pnl = num(me.pnl);
  const deposits = num(me.deposits);
  const positions = [...me.positions].sort((a, b) => Math.abs(num(b.notional)) - Math.abs(num(a.notional)));
  const signOut = async () => {
    await api("/api/logout", {}).catch(() => undefined);
    setToken(null);
  };

  return (
    <div className="s-page">
      <section className="s-pf-head">
        <div>
          <h1 className="s-h1">Portfolio</h1>
          <p className="s-pf-head__value">{usd(me.equity)}</p>
          <p className={`s-pf-head__pnl ${tone(pnl)}`}>
            {signedUsd(pnl)}
            {deposits > 0 ? ` (${pct(pnl / deposits)})` : ""} all time
          </p>
        </div>
        <div className="s-account__side">
          <span className="s-meta">Signed in as {me.account.username}</span>
          <a className="s-btn s-btn--tonal s-btn--sm" href="/developers/#keys">
            API keys
          </a>
          <button type="button" className="s-btn s-btn--tonal s-btn--sm" onClick={signOut}>
            Sign out
          </button>
        </div>
      </section>

      <div className="s-stats">
        <div className="s-stat">
          <span>Open gain or loss</span>
          <b className={tone(num(me.upnl))}>{signedUsd(me.upnl)}</b>
          <small>{positions.length === 1 ? "On 1 holding" : `On ${positions.length} holdings`}</small>
        </div>
        <div className="s-stat">
          <span>Closed gain or loss</span>
          <b className={tone(view.closed)}>{signedUsd(view.closed)}</b>
          <small>From your recent trades</small>
        </div>
        <div className="s-stat">
          <span>Holding costs</span>
          <b className={tone(-view.paid)}>{signedUsd(-view.paid)}</b>
          <small>{view.paid > 0 ? "Paid" : "Earned"} over {me.fundingPayments.length} payments</small>
        </div>
        <div className="s-stat">
          <span>Available</span>
          <b>{usd(me.freeCollateral, 0)}</b>
          <small>To open new trades</small>
        </div>
      </div>

      <section className="s-section" aria-labelledby="s-pf-hold">
        <div className="s-section__head">
          <h2 className="s-h2" id="s-pf-hold">
            What you hold
          </h2>
          {positions.length > 0 && <span className="s-muted">{positions.length === 1 ? "1 holding" : `${positions.length} holdings`}</span>}
        </div>
        {positions.length ? (
          <div className="s-grid s-grid--wide">
            {positions.map((p) => (
              <PositionCard key={p.market} p={p} />
            ))}
          </div>
        ) : (
          <div className="s-empty s-card">
            <h3>You don't hold anything yet</h3>
            <p>Teams move slower and allow up to 10× leverage, so they make a good first trade.</p>
            <a className="s-btn s-btn--primary" href={simpleHref("trade")}>
              Make your first trade
            </a>
          </div>
        )}
      </section>

      {me.orders.length > 0 && (
        <section className="s-section">
          {Object.entries(
            me.orders.reduce<Record<string, typeof me.orders>>((acc, o) => {
              (acc[o.market] ??= []).push(o);
              return acc;
            }, {}),
          ).map(([sym, list]) => (
            <div key={sym} className="s-pf-orders">
              <a className="s-pf-orders__name" href={tradeHref(sym, markets.get(sym)?.league)}>
                {markets.get(sym)?.name ?? sym}
              </a>
              <Orders orders={list} kind={markets.get(sym)?.kind ?? "team"} dp={markets.get(sym)?.priceDp ?? 2} />
            </div>
          ))}
        </section>
      )}

      <section className="s-section" aria-labelledby="s-pf-activity">
        <div className="s-section__head">
          <h2 className="s-h2" id="s-pf-activity">
            Recent activity
          </h2>
        </div>
        {view.rows.length ? (
          <ul className="s-card s-activity">
            {view.rows.map((r, i) => (
              <li key={`${r.ts}-${i}`}>
                <span>
                  <b>{r.text}</b>
                  <small>{timeAgo(r.ts)}</small>
                </span>
                {r.amount !== null && <span className={`s-activity__amt ${tone(r.amount)}`}>{signedUsd(r.amount)}</span>}
              </li>
            ))}
          </ul>
        ) : (
          <p className="s-muted">Your trades and holding costs show up here.</p>
        )}
      </section>
    </div>
  );
}
