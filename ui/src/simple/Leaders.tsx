import { useAtomValue } from "jotai";
import { useEffect, useState } from "react";
import { api } from "../api/client";
import type { LeaderRow } from "../api/types";
import { num, pct, tone, usd } from "../lib/format";
import { marketMapAtom, meAtom } from "../state/atoms";
import { tradeHref } from "./route";

export function Leaders() {
  const me = useAtomValue(meAtom);
  const markets = useAtomValue(marketMapAtom);
  const [rows, setRows] = useState<LeaderRow[] | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const load = () =>
      api<{ rows: LeaderRow[] }>("/api/leaderboard")
        .then((r) => {
          setRows(r.rows);
          setFailed(false);
        })
        .catch(() => setFailed(true));
    load();
    const id = window.setInterval(load, 15_000);
    return () => window.clearInterval(id);
  }, []);

  const mine = me?.account.username;

  return (
    <div className="s-page">
      <h1 className="s-h1">Leaderboard</h1>
      <p className="s-lede">Who has grown their balance the most. People and trading bots are ranked together.</p>

      {!rows ? (
        failed ? (
          <div className="s-empty s-card s-section">
            <h3>We couldn't load the rankings</h3>
            <p>Check your connection. The page tries again in a few seconds.</p>
          </div>
        ) : (
          <div className="s-card s-leaders s-section" aria-busy="true">
            {Array.from({ length: 6 }, (_, i) => (
              <span key={i} className="s-skel" style={{ height: 36, margin: "12px 20px" }} />
            ))}
          </div>
        )
      ) : (
        <ol className="s-card s-leaders s-section">
          <li className="s-leaders__cols" aria-hidden="true">
            <span>#</span>
            <span>Trader</span>
            <span>Balance</span>
            <span>Gain</span>
            <span>Biggest holding</span>
          </li>
          {rows.map((r, i) => {
            const you = r.username === mine;
            const top = r.top ? markets.get(r.top.market) : null;
            const up = r.top ? num(r.top.size) > 0 : false;
            return (
              <li key={r.username} className={you ? "is-you" : undefined}>
                <span className="s-leaders__rank">{i + 1}</span>
                <span className="s-leaders__name">
                  <b>{r.username}</b>
                  {you && <small>You</small>}
                </span>
                <span className="s-leaders__bal">{usd(r.equity, 0)}</span>
                <span className={`s-leaders__gain ${tone(r.pnlPct)}`}>{pct(r.pnlPct)}</span>
                <span className="s-leaders__top">
                  {r.top ? (
                    <a href={tradeHref(r.top.market, top?.league)}>
                      <span className={up ? "up" : "down"}>{up ? "Long" : "Short"}</span> {top?.name ?? r.top.market}
                      {top?.league && top.league !== "pro" && <span className="s-tag">{top.league === "college" ? "College" : "La Liga"}</span>}
                    </a>
                  ) : (
                    <span className="s-muted">Nothing open</span>
                  )}
                </span>
              </li>
            );
          })}
        </ol>
      )}
    </div>
  );
}
