import { useAtomValue } from "jotai";
import { ColorType, LineSeries, createChart, type UTCTimestamp } from "lightweight-charts";
import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api/client";
import type { GameDetail, Venue, VenueMarket } from "../api/types";
import { Change, Empty, MarketIdent, TeamMark } from "../components/common";
import { ArrowLeftIcon, ExternalIcon } from "../components/icons";
import { compactUsd, kickoff, num, timeAgo, visibleTeamColor } from "../lib/format";
import { href, leagueAtom, leagueTeamsAtom, marketMapAtom, marketsAtom, themeAtom } from "../state/atoms";

const VENUE_NAME: Record<Venue, string> = { polymarket: "Polymarket", kalshi: "Kalshi" };
const cents = (p: number | null | undefined) => (p === null || p === undefined ? "—" : `${(p * 100).toFixed(p < 0.1 || p > 0.9 ? 1 : 0)}¢`);
const pctOf = (p: number | null | undefined) => (p === null || p === undefined ? "—" : `${(p * 100).toFixed(0)}%`);

function cssVar(name: string) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** Home-team win probability over time, one line, 0–100%. */
function OddsChart({ history, homeAbbr, color }: { history: [number, number][]; homeAbbr: string; color: string }) {
  const host = useRef<HTMLDivElement>(null);
  const theme = useAtomValue(themeAtom);
  useEffect(() => {
    if (!host.current) return;
    const grid = cssVar("--border");
    const chart = createChart(host.current, {
      autoSize: true,
      layout: { background: { type: ColorType.Solid, color: "transparent" }, textColor: cssVar("--text-3"), fontFamily: cssVar("--font-ui"), fontSize: 12, attributionLogo: false },
      grid: { vertLines: { color: grid }, horzLines: { color: grid } },
      rightPriceScale: { borderColor: grid, scaleMargins: { top: 0.1, bottom: 0.1 } },
      timeScale: { borderColor: grid, timeVisible: true, secondsVisible: false },
      localization: { priceFormatter: (p: number) => `${p.toFixed(0)}%` },
    });
    const line = chart.addSeries(LineSeries, { color, lineWidth: 2, priceLineVisible: true, lastValueVisible: true, title: `${homeAbbr} wins` });
    const seen = new Set<number>();
    const data = history
      .filter(([t]) => (seen.has(t) ? false : (seen.add(t), true)))
      .sort((a, b) => a[0] - b[0])
      .map(([t, p]) => ({ time: t as UTCTimestamp, value: p * 100 }));
    line.setData(data);
    chart.timeScale().fitContent();
    return () => chart.remove();
  }, [history, homeAbbr, color, theme]);
  if (history.length < 2) return <div className="empty">No price history yet.</div>;
  return <div ref={host} style={{ position: "absolute", inset: 0 }} />;
}

function LineRows({ title, rows }: { title: string; rows: { label: string; prob: number }[] }) {
  return (
    <div className="card">
      <div className="card-h">
        <h3>{title}</h3>
      </div>
      {rows.length === 0 ? (
        <div className="empty">No lines listed.</div>
      ) : (
        <div className="lines-list">
          {rows.map((r) => (
            <div key={r.label} className="line-row">
              <span>{r.label}</span>
              <span className="line-bar" aria-hidden="true">
                <span style={{ width: `${r.prob * 100}%` }} />
              </span>
              <b>{(r.prob * 100).toFixed(0)}%</b>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export function GamePage({ id }: { id: string }) {
  const teams = useAtomValue(leagueTeamsAtom);
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const lq = league === "pro" ? "" : `league=${league}`;
  const markets = useAtomValue(marketMapAtom);
  const all = useAtomValue(marketsAtom);
  const [detail, setDetail] = useState<GameDetail | null>(null);
  const [venue, setVenue] = useState<Venue>(() => {
    try {
      return (localStorage.getItem("gridiron.venue") as Venue) || "polymarket";
    } catch {
      return "polymarket";
    }
  });
  const [mkt, setMkt] = useState<VenueMarket | null>(null);
  const [mktError, setMktError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let stop = false;
    const load = () => api<GameDetail>(`/api/game/${encodeURIComponent(id)}${lq ? `?${lq}` : ""}`).then((d) => !stop && setDetail(d)).catch(() => undefined);
    load();
    const t = window.setInterval(load, 30_000);
    return () => {
      stop = true;
      window.clearInterval(t);
    };
  }, [id, lq]);

  useEffect(() => {
    let stop = false;
    setLoading(true);
    setMkt(null);
    setMktError(null);
    try {
      localStorage.setItem("gridiron.venue", venue);
    } catch {
      /* ignore */
    }
    const load = () =>
      api<VenueMarket>(`/api/game/${encodeURIComponent(id)}/markets?source=${venue}${lq ? `&${lq}` : ""}`)
        .then((m) => {
          if (stop) return;
          setMkt(m);
          setMktError(null);
        })
        .catch((e) => !stop && setMktError((e as Error).message))
        .finally(() => !stop && setLoading(false));
    load();
    const t = window.setInterval(load, 20_000);
    return () => {
      stop = true;
      window.clearInterval(t);
    };
  }, [id, venue, lq]);

  const g = detail?.game;
  const homeColor = useMemo(() => (g ? visibleTeamColor(teams[g.home.abbr]?.team.color, teams[g.home.abbr]?.team.altColor, "var(--series-1)") : "#3987e5"), [g, teams]);
  const resolvedColor = homeColor.startsWith("var(") ? cssVar(homeColor.slice(4, -1)) : homeColor;

  if (!detail || !g) {
    return (
      <div className="page">
        <a className="back-link" href={href("games")}><ArrowLeftIcon /> All games</a>
        <div className="card" style={{ height: 220, padding: 24 }}>
          <div className="skeleton" style={{ height: "100%" }} />
        </div>
      </div>
    );
  }

  // soccer lists the home club first
  const sides = spain
    ? [
        { s: g.home, info: detail.home, home: true },
        { s: g.away, info: detail.away, home: false },
      ]
    : [
        { s: g.away, info: detail.away, home: false },
        { s: g.home, info: detail.home, home: true },
      ];
  const spreadRows = (mkt?.spreads ?? []).map((r) => ({ label: `${r.team} ${r.line > 0 ? "+" : ""}${r.line}`, prob: r.prob }));
  const totalRows = (mkt?.totals ?? []).map((r) => ({ label: `Over ${r.line}`, prob: r.over }));
  const compare = [
    { name: "Polymarket", p: g.polymarket?.homeProb ?? null },
    { name: "Kalshi", p: g.kalshi?.homeProb ?? null },
    { name: "Point spread (implied)", p: detail.homeImpliedWinProb },
  ];

  return (
    <div className="page">
      <a className="back-link" href={href("games")}>
        <ArrowLeftIcon /> All games
      </a>

      <section className="card scoreboard" aria-label="Scoreboard">
        {sides.map(({ s, info, home }) => (
          <div key={s.abbr} className={`sb-team${home ? " home" : ""}`} style={{ order: home === spain ? 1 : 3 }}>
            <TeamMark abbr={s.abbr} size={56} league={league} />
            <div className="sb-team-name">
              <b>{info.team?.name ?? s.abbr}</b>
              <small>
                {info.record ?? s.record ?? ""} · {home ? "home" : "away"}
              </small>
            </div>
            {g.state !== "pre" && <span className="sb-score">{s.score ?? 0}</span>}
          </div>
        ))}
        <div className="sb-mid" style={{ order: 2 }}>
          {g.state === "in" ? <span className="pill live">{g.shortDetail}</span> : <b>{g.state === "post" ? g.detail : kickoff(g.ts)}</b>}
          <span>{[g.tv, g.venue].filter(Boolean).join(" · ")}</span>
          {g.situation && <span>{g.situation}</span>}
        </div>
      </section>

      <div className="venue-bar">
        <div className="seg" role="group" aria-label="Prediction market">
          {(["polymarket", "kalshi"] as Venue[]).map((v) => (
            <button key={v} aria-pressed={venue === v} onClick={() => setVenue(v)}>
              {VENUE_NAME[v]}
            </button>
          ))}
        </div>
        <span className="dim">Live odds from {VENUE_NAME[venue]}, read-only. Orders are placed on {VENUE_NAME[venue]} itself.</span>
        {mkt && (
          <a className="btn venue-out" href={mkt.url} target="_blank" rel="noopener noreferrer">
            Open on {VENUE_NAME[venue]} <ExternalIcon size={16} />
          </a>
        )}
      </div>

      <div className="game-layout">
        <div style={{ display: "flex", flexDirection: "column", gap: 20 }}>
          <div className="card">
            <div className="card-h">
              <h2>{mkt?.draw ? "Home, draw or away" : "Who wins"}</h2>
              {mkt && <span className="dim secondary">Updated {timeAgo(mkt.updatedTs)}</span>}
            </div>
            {loading && !mkt ? (
              <div style={{ padding: 22 }}>
                <div className="skeleton" style={{ height: 120 }} />
              </div>
            ) : mktError || !mkt ? (
              <Empty title={`${VENUE_NAME[venue]} doesn't have this game right now`}>
                {mktError ?? "Try the other market."}
                <div style={{ marginTop: 12 }}>
                  <button className="btn" onClick={() => setVenue(venue === "polymarket" ? "kalshi" : "polymarket")}>
                    Show {VENUE_NAME[venue === "polymarket" ? "kalshi" : "polymarket"]} instead
                  </button>
                </div>
              </Empty>
            ) : (
              <>
                <div className={`odds-head${mkt.draw ? " odds-head--three" : ""}`}>
                  {(spain ? [mkt.home, mkt.away] : [mkt.away, mkt.home]).map((side, i) => (
                    <div key={side.abbr} className="odds-side" style={{ order: i * 2 }}>
                      <span className="odds-side-top">
                        <TeamMark abbr={side.abbr} size={28} league={league} />
                        {teams[side.abbr]?.team.short ?? side.abbr}
                      </span>
                      <span className="big">{pctOf(side.prob)}</span>
                      <small>
                        Bid {cents(side.bid)} · Ask {cents(side.ask)}
                      </small>
                    </div>
                  ))}
                  {mkt.draw && (
                    <div className="odds-side odds-side--draw" style={{ order: 1 }}>
                      <span className="odds-side-top">Draw</span>
                      <span className="big">{pctOf(mkt.draw.prob)}</span>
                      <small>
                        Bid {cents(mkt.draw.bid)} · Ask {cents(mkt.draw.ask)}
                      </small>
                    </div>
                  )}
                </div>
                <div className="odds-chart">
                  <OddsChart history={mkt.history} homeAbbr={mkt.home.abbr} color={resolvedColor || "#3987e5"} />
                </div>
                <dl className="odds-stats" style={{ margin: 0 }}>
                  <div>
                    <dt>Volume</dt>
                    <dd>{venue === "kalshi" ? `${compactUsd(mkt.volume).replace("$", "")} contracts` : compactUsd(mkt.volume)}</dd>
                  </div>
                  <div>
                    <dt>24h volume</dt>
                    <dd>{mkt.volume24h === null ? "—" : venue === "kalshi" ? compactUsd(mkt.volume24h).replace("$", "") : compactUsd(mkt.volume24h)}</dd>
                  </div>
                  <div>
                    <dt>{venue === "kalshi" ? "Open interest" : "Liquidity"}</dt>
                    <dd>{venue === "kalshi" ? compactUsd(mkt.openInterest ?? 0).replace("$", "") : compactUsd(mkt.liquidity ?? 0)}</dd>
                  </div>
                  <div>
                    <dt>Price history</dt>
                    <dd>{mkt.history.length > 1 ? "Last 7 days, hourly" : "—"}</dd>
                  </div>
                </dl>
              </>
            )}
          </div>

          <div className="card">
            <div className="card-h">
              <h2>Trade this matchup on Franchise</h2>
              <span className="dim secondary">{spain ? "Club and player perpetuals" : college ? "Player perpetuals" : "Franchise and player perpetuals"}</span>
            </div>
            <div className="trade-matchup">
              {sides.map(({ s }) => {
                const fm = college ? undefined : markets.get(spain ? (teams[s.abbr]?.symbol ?? s.abbr) : s.abbr);
                const roster = all.filter((m) => m.kind === "player" && m.team === s.abbr && (m.league ?? "pro") === league && !m.delisted).sort((a, b) => b.anchor - a.anchor);
                return (
                  <div key={s.abbr}>
                    {fm && (
                      <a className="tm-franchise" href={href("trade", fm.symbol)}>
                        <MarketIdent m={fm} size={32} sub={spain ? "Whole-club perp" : "Whole-franchise perp"} />
                        <span style={{ textAlign: "right" }}>
                          <b className="num">${fm.mark.toFixed(2)}B</b>
                          <br />
                          <Change v={fm.change24h} />
                        </span>
                      </a>
                    )}
                    <div className="roster">
                      {roster.map((m) => (
                        <a key={m.symbol} href={href("trade", m.symbol)} className="roster-item" style={{ justifyContent: "space-between" }}>
                          <MarketIdent m={m} size={28} sub={`${m.pos}${m.status !== "Active" ? ` · ${m.status}` : ""}`} />
                          <span className="roster-text end">
                            <b className="num">${m.mark.toFixed(1)}M</b>
                            <Change v={m.change24h} />
                          </span>
                        </a>
                      ))}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 20 }}>
          <div className="card">
            <div className="card-h">
              <h3>{g.home.abbr} to win, by source</h3>
            </div>
            {compare.map((c) => (
              <div key={c.name} className="compare-row">
                <span>{c.name}</span>
                <span className="line-bar" style={{ width: 120 }} aria-hidden="true">
                  <span style={{ width: `${(c.p ?? 0) * 100}%` }} />
                </span>
                <b>{pctOf(c.p)}</b>
              </div>
            ))}
          </div>
          <LineRows title="Spread" rows={spreadRows} />
          <LineRows title={spain ? "Total goals" : "Total points"} rows={totalRows} />
          {g.spreadText && (
            <p className="dim secondary" style={{ margin: 0 }}>
              Sportsbook line {g.spreadText}
              {g.overUnder ? `, total ${g.overUnder}` : ""}. Polymarket volume {compactUsd(num(g.polymarket?.volume ?? 0))}.
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
