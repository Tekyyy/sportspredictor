import { useAtomValue, useSetAtom } from "jotai";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { api } from "../api/client";
import type { Game, MarketSummary } from "../api/types";
import { Change, DIVISIONS, Empty, MarketIdent, PlayerMark, SectionHead, Sparkline, StatusPill, TeamMark } from "../components/common";
import { annualized, compactUsd, countdown, intervalLabel, kickoff, num, ordinal, pct, rate, signedUsd, timeAgo, tone, usd, valuation } from "../lib/format";
import { authModalAtom, href, leagueAtom, leagueMarketsAtom, leagueTeamsAtom, marketMapAtom, marketsMetaAtom, meAtom, sparklinesAtom } from "../state/atoms";
import { collegeBoardStats } from "../simple/calc";
import { winChance } from "../simple/Games";
import { leagueParam } from "../simple/route";

function heatColor(v: number): string {
  const a = Math.min(1, Math.abs(v) / 0.03);
  if (Math.abs(v) < 0.0005) return "var(--surface-2)";
  const c = v > 0 ? "var(--up)" : "var(--down)";
  return `color-mix(in srgb, ${c} ${Math.round(10 + a * 45)}%, var(--surface-2))`;
}

/** The lit, fluted panel from the landing page, holding one dark piece of the product. */
function AccountCard() {
  const me = useAtomValue(meAtom);
  const markets = useAtomValue(marketMapAtom);
  const spain = useAtomValue(leagueAtom) === "spain";
  if (!me) {
    return (
      <div className="lit-card">
        <div className="lit-card-h">
          <b>Two kinds of contract</b>
          <span className="pill accent">$100,000 play money</span>
        </div>
        <dl className="spec">
          <div>
            <dt>{spain ? "Clubs" : "Franchises"}</dt>
            <dd>1 contract = $10 × price in $B</dd>
            <dd className="dim">Up to {spain ? "5" : "10"}× · funding every hour</dd>
          </div>
          <div>
            <dt>Players</dt>
            <dd>1 contract = $1 × price in $M</dd>
            <dd className="dim">Up to {spain ? "4" : "5"}×, 2× when {spain ? "out" : "injured"} · funding every hour</dd>
          </div>
          <div>
            <dt>Funding</dt>
            <dd>Premium over a blended oracle</dd>
            <dd className="dim">Book EMA and fair value, weighted by depth</dd>
          </div>
        </dl>
      </div>
    );
  }
  const pnl = num(me.pnl);
  return (
    <div className="lit-card">
      <div className="lit-card-h">
        <b>Your account</b>
        <a className="card-link" href={href("portfolio")}>See your portfolio</a>
      </div>
      <div className="lit-equity num">{usd(me.equity)}</div>
      <div className={`num ${tone(pnl)}`} style={{ fontSize: 14 }}>
        {signedUsd(pnl)} ({pct(pnl / Math.max(1, num(me.deposits)))}) all-time
      </div>
      <dl className="lit-kv">
        <div><dt>Unrealized</dt><dd className={`num ${tone(num(me.upnl))}`}>{signedUsd(me.upnl)}</dd></div>
        <div><dt>Free collateral</dt><dd className="num">{usd(me.freeCollateral, 0)}</dd></div>
        <div><dt>Leverage</dt><dd className="num">{me.accountLeverage.toFixed(2)}×</dd></div>
      </dl>
      {me.positions.length > 0 ? (
        <div className="lit-pos">
          {me.positions.slice(0, 3).map((p) => {
            const m = markets.get(p.market);
            const long = num(p.size) > 0;
            return (
              <a key={p.market} href={href("trade", p.market)} className="lit-pos-row">
                {m ? <MarketIdent m={m} size={24} sub={`${long ? "Long" : "Short"} ${Math.abs(num(p.size))}`} /> : <b>{p.market}</b>}
                <span className={`num ${tone(num(p.upnl))}`}>{signedUsd(p.upnl)}</span>
              </a>
            );
          })}
          {me.positions.length > 3 && <a className="card-link" href={href("trade")}>{me.positions.length - 3} more in the terminal</a>}
        </div>
      ) : (
        <p className="dim" style={{ margin: "14px 0 0", fontSize: 14 }}>No open positions. Franchises move slower and allow 10× leverage.</p>
      )}
    </div>
  );
}

function GamesStrip({ games }: { games: Game[] }) {
  const teams = useAtomValue(leagueTeamsAtom);
  const league = useAtomValue(leagueAtom);
  const markets = useAtomValue(marketMapAtom);
  const list = games.filter((g) => g.state !== "post").slice(0, 6);
  if (list.length === 0) return <div className="card"><Empty title="No upcoming games loaded" /></div>;
  return (
    <div className="dash-games">
      {list.map((g) => (
        <a key={g.id} href={href("games", g.id)} className="dash-game">
          <div className="dash-game-top">
            {g.state === "in" ? <span className="pill live">{g.shortDetail}</span> : <span>{kickoff(g.ts)}</span>}
            <span className="dim">{g.tv}</span>
          </div>
          {(league === "spain" ? [g.home, g.away] : [g.away, g.home]).map((s) => {
            // a school has no market; a pro franchise and a Spanish club do
            const m = league === "college" ? undefined : markets.get(league === "spain" ? (teams[s.abbr]?.symbol ?? s.abbr) : s.abbr);
            const odds = g.polymarket ? winChance(g, null) : null;
            const p = odds ? (s === g.home ? odds.pct.home : odds.pct.away) / 100 : null;
            return (
              <div key={s.abbr} className="dash-game-team">
                <TeamMark abbr={s.abbr} size={24} league={league} />
                <b>{teams[s.abbr]?.team.short ?? s.abbr}</b>
                <span className="dim num">{g.state === "pre" ? s.record : s.score}</span>
                <span className="num dash-game-odds" title="Polymarket win probability">{p !== null ? `${(p * 100).toFixed(0)}%` : m ? `$${m.mark.toFixed(2)}B` : ""}</span>
              </div>
            );
          })}
          <div className="dash-game-foot">
            {g.polymarket
              ? `Polymarket${g.polymarket.drawProb != null ? ` · draw ${winChance(g, null)?.pct.draw ?? 0}%` : ""} · ${compactUsd(g.polymarket.volume)} vol`
              : g.kalshi?.drawProb != null
                ? `Kalshi · draw ${winChance(g, null)?.pct.draw ?? 0}%`
                : g.spreadText ?? "No line yet"}
          </div>
        </a>
      ))}
    </div>
  );
}

/** College's board in the franchise board's shape: 8 columns of 4 — each position's 8 most
 *  valuable players over two columns (QBs 1–4, QBs 5–8, then RBs, WRs, TEs). */
function PlayerHeatmap({ markets }: { markets: MarketSummary[] }) {
  const columns = (["QB", "RB", "WR", "TE"] as const).flatMap((pos) => {
    const top = markets.filter((m) => m.kind === "player" && m.pos === pos).sort((a, b) => b.mark - a.mark).slice(0, 8);
    return [
      { name: `${pos}s 1–4`, rows: top.slice(0, 4) },
      { name: `${pos}s 5–8`, rows: top.slice(4, 8) },
    ];
  });
  const last = (n: string) => n.replace(/\s+(Jr|Sr|II|III|IV)\.?$/i, "").split(/\s+/).pop() ?? n;
  return (
    <div className="card heat">
      {columns.map((c) => (
        <div key={c.name} className="heat-div">
          <span className="heat-div-name">{c.name}</span>
          {c.rows.length === 0 && <div className="heat-tile skeleton" />}
          {c.rows.map((m) => (
            <a key={m.symbol} href={href("trade", m.symbol)} className="heat-tile" style={{ background: heatColor(m.change24h) }} title={`${m.name}: ${valuation(m, m.mark)}, ${pct(m.change24h)} in 24h`}>
              <span className="heat-mark"><PlayerMark name={m.name} team={m.team} src={m.image} size={26} league="college" /></span>
              <span className="heat-sym">{last(m.name)}</span>
              <span className="num heat-px">{valuation(m, m.mark)}</span>
              <span className={`num heat-ch ${tone(m.change24h)}`}>{pct(m.change24h, 2)}</span>
            </a>
          ))}
        </div>
      ))}
    </div>
  );
}

/** La Liga's board: the twenty clubs by place in the table, four to a column. */
function ClubHeatmap({ markets }: { markets: MarketSummary[] }) {
  const clubs = useAtomValue(leagueTeamsAtom);
  const place = (m: MarketSummary) => clubs[m.team]?.standing?.seed ?? 99;
  const ordered = markets.filter((m) => m.kind === "team").sort((a, b) => place(a) - place(b) || b.mark - a.mark);
  const columns = Array.from({ length: Math.max(1, Math.ceil(ordered.length / 4)) }, (_, i) => ({ name: `${ordinal(i * 4 + 1)}–${ordinal(i * 4 + 4)}`, rows: ordered.slice(i * 4, i * 4 + 4) }));
  return (
    <div className="card heat heat--five">
      {columns.map((c) => (
        <div key={c.name} className="heat-div">
          <span className="heat-div-name">{c.name}</span>
          {c.rows.length === 0 && <div className="heat-tile skeleton" />}
          {c.rows.map((m) => (
            <a key={m.symbol} href={href("trade", m.symbol)} className="heat-tile" style={{ background: heatColor(m.change24h) }} title={`${m.name}: ${valuation(m, m.mark)}, ${pct(m.change24h)} in 24h`}>
              <span className="heat-mark"><TeamMark abbr={m.team} size={26} league="spain" /></span>
              <span className="heat-sym">{m.team}</span>
              <span className="num heat-px">${m.mark.toFixed(2)}B</span>
              <span className={`num heat-ch ${tone(m.change24h)}`}>{pct(m.change24h, 2)}</span>
            </a>
          ))}
        </div>
      ))}
    </div>
  );
}

function Heatmap() {
  const markets = useAtomValue(marketMapAtom);
  return (
    <div className="card heat">
      {DIVISIONS.map((d) => (
        <div key={d.name} className="heat-div">
          <span className="heat-div-name">{d.name}</span>
          {d.teams.map((t) => {
            const m = markets.get(t);
            if (!m) return <div key={t} className="heat-tile skeleton" />;
            return (
              <a key={t} href={href("trade", t)} className="heat-tile" style={{ background: heatColor(m.change24h) }} title={`${m.name}: $${m.mark.toFixed(3)}B, ${pct(m.change24h)} in 24h`}>
                <span className="heat-mark"><TeamMark abbr={t} size={26} /></span>
                <span className="heat-sym">{t}</span>
                <span className="num heat-px">${m.mark.toFixed(2)}B</span>
                <span className={`num heat-ch ${tone(m.change24h)}`}>{pct(m.change24h, 2)}</span>
              </a>
            );
          })}
        </div>
      ))}
    </div>
  );
}

function MoverList({ title, rows, metric, empty }: { title: string; rows: MarketSummary[]; metric: (m: MarketSummary) => ReactNode; empty?: string }) {
  const sparks = useAtomValue(sparklinesAtom);
  return (
    <div className="card dash-list">
      <h3>{title}</h3>
      <div>
        {rows.length === 0 && <Empty title={empty ?? "Waiting for trading activity"} />}
        {rows.map((m) => (
          <a key={m.symbol} href={href("trade", m.symbol)} className="list-row">
            <MarketIdent m={m} size={28} sub={m.kind === "team" ? (m.league === "spain" ? "Club" : "Franchise") : `${m.pos} · ${m.team}`} />
            <Sparkline data={sparks[m.symbol]} width={64} height={22} />
            <span className="list-row-end">
              <b className="num">{valuation(m, m.mark)}</b>
              {metric(m)}
            </span>
          </a>
        ))}
      </div>
    </div>
  );
}

export function Dashboard() {
  const markets = useAtomValue(leagueMarketsAtom);
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const cstats = useMemo(() => collegeBoardStats(markets), [markets]);
  const meta = useAtomValue(marketsMetaAtom);
  const me = useAtomValue(meAtom);
  const setAuth = useSetAtom(authModalAtom);
  const [games, setGames] = useState<Game[]>([]);
  // college: the season and week of its own schedule (the pro feed's are in meta)
  const [week, setWeek] = useState<{ season: number; week: number; scoresTs: number } | null>(null);

  useEffect(() => {
    const load = () =>
      api<{ games: { game: Game }[]; season: number; week: number; scoresTs: number }>(`/api/games${leagueParam(league)}`)
        .then((r) => {
          setGames(r.games.map((x) => x.game));
          setWeek({ season: r.season, week: r.week, scoresTs: r.scoresTs });
        })
        .catch(() => undefined);
    load();
    const id = window.setInterval(load, 60_000);
    return () => window.clearInterval(id);
  }, [league]);

  const stats = useMemo(() => {
    const teams = markets.filter((m) => m.kind === "team");
    const cap = teams.reduce((s, m) => s + m.mark, 0);
    const cap24 = teams.reduce((s, m) => s + m.open24h, 0);
    const players = markets.filter((m) => m.kind === "player");
    return {
      clubs: teams.length,
      leagueIndex: teams.length ? cap / teams.length : 0,
      leagueChange: cap24 > 0 ? cap / cap24 - 1 : 0,
      cap,
      players: players.length,
      playerCap: players.reduce((s, m) => s + m.mark, 0),
      volume: markets.reduce((s, m) => s + m.volume24h, 0),
      oi: markets.reduce((s, m) => s + m.openInterestUsd, 0),
    };
  }, [markets]);

  const next = games.find((g) => g.state === "pre");
  const live = games.filter((g) => g.state === "in").length;
  const byChange = [...markets].sort((a, b) => b.change24h - a.change24h);
  const gainers = byChange.slice(0, 5).filter((m) => m.change24h > 0);
  const losers = byChange.slice(-5).reverse().filter((m) => m.change24h < 0);
  const edges = [...markets].sort((a, b) => Math.abs(b.mark / b.anchor - 1) - Math.abs(a.mark / a.anchor - 1)).slice(0, 5);
  const fundingHot = [...markets].sort((a, b) => Math.abs(annualized(b.funding.predicted, b.funding.intervalSecs)) - Math.abs(annualized(a.funding.predicted, a.funding.intervalSecs))).slice(0, 5);
  const hurt = markets.filter((m) => m.kind === "player" && m.status !== "Active").sort((a, b) => b.anchor - a.anchor).slice(0, 5);
  const mine = new Set(markets.map((m) => m.symbol));
  // the most valuable market (in Spain a club: clubs are in $B, players in $M)
  const top = [...markets].filter((m) => !spain || m.kind === "team").sort((a, b) => b.mark - a.mark)[0]?.symbol;
  const firstTrade = me?.positions.find((p) => mine.has(p.market))?.market ?? (league === "pro" ? "KC" : top) ?? "KC";

  return (
    <div className="page dash">
      <section className="dash-hero">
        <div className="dash-hero-text">
          <span className="eyebrow">
            <i className={`dot${meta.feed?.source === "espn" ? " on" : ""}`} />
            {college
              ? week && week.season
                ? `College ${week.season} season · Week ${week.week} · scores ${timeAgo(week.scoresTs)}`
                : "Loading the season…"
              : spain
                ? week && week.season
                  ? `${week.season}–${String((week.season + 1) % 100).padStart(2, "0")} season · Round ${week.week} · scores ${timeAgo(week.scoresTs)}`
                  : "Loading the season…"
              : meta.feed
                ? `${meta.feed.season} season · Week ${meta.feed.week} · scores ${timeAgo(meta.feed.scoresTs)}`
                : "Loading the league…"}
          </span>
          <h1>{college ? "College board" : spain ? "La Liga board" : "League board"}</h1>
          <p className="lead">
            {spain
              ? me
                ? "Your account, this round's games and how every club and starter moved in the last 24 hours."
                : `All ${stats.clubs || 20} La Liga clubs and their ${stats.players || 220} regular starters, priced live from results and stats.`
              : college
              ? `${cstats.players || "About 400"} starting quarterbacks, running backs and receivers at the 68 biggest college programs, priced live from their stats.`
              : me
              ? "Your account, this week's games and how every franchise and starter moved in the last 24 hours."
              : `All 32 franchises and ${stats.players || 544} starters, priced live from scores and stats. Go long or short with $100,000 in play money.`}
          </p>
          <div className="dash-actions">
            <a className="btn btn-primary btn-lg" href={href("trade", firstTrade)}>
              Start trading
              <svg className="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8h9M8.5 4.5 12 8l-3.5 3.5" /></svg>
            </a>
            {me ? (
              <a className="btn btn-lg" href={href("games")}>{spain ? "See this round's games" : "See this week's games"}</a>
            ) : (
              <button className="btn btn-lg" onClick={() => setAuth("waitlist")}>Join the waitlist</button>
            )}
          </div>
          {live > 0 && <span className="pill live">{live} game{live > 1 ? "s" : ""} live · funding risk ×1.5 on those markets</span>}
        </div>
        <div className="lit">
          <AccountCard />
        </div>
      </section>

      <div className="dash-stats">
        {college ? (
          <>
            <div className="dash-stat"><span>Average player</span><b className="num"><Change v={cstats.avgChange} /></b><small>The typical move, 24h</small></div>
            <div className="dash-stat"><span>Player value</span><b className="num">${cstats.total.toFixed(1)}M</b><small>{cstats.players} college players</small></div>
          </>
        ) : spain ? (
          <>
            <div className="dash-stat"><span>Club index</span><b className="num">${stats.leagueIndex.toFixed(3)}B</b><small><Change v={stats.leagueChange} /> average club, 24h</small></div>
            <div className="dash-stat"><span>Division value</span><b className="num">${stats.cap.toFixed(1)}B</b><small>All {stats.clubs} clubs at mark</small></div>
            <div className="dash-stat"><span>Player market</span><b className="num">${(stats.playerCap / 1000).toFixed(2)}B</b><small>{stats.players} starters listed</small></div>
          </>
        ) : (
          <>
        <div className="dash-stat"><span>Franchise index</span><b className="num">${stats.leagueIndex.toFixed(3)}B</b><small><Change v={stats.leagueChange} /> average franchise, 24h</small></div>
        <div className="dash-stat"><span>League value</span><b className="num">${stats.cap.toFixed(1)}B</b><small>All 32 franchises at mark</small></div>
        <div className="dash-stat"><span>Player market</span><b className="num">${(stats.playerCap / 1000).toFixed(2)}B</b><small>{stats.players} starters listed</small></div>
          </>
        )}
        <div className="dash-stat"><span>24h volume</span><b className="num">{compactUsd(stats.volume)}</b><small>Open interest {compactUsd(stats.oi)}</small></div>
        <div className="dash-stat"><span>Insurance fund</span><b className="num">{compactUsd(meta.insurance)}</b><small>Backstops liquidations</small></div>
        <div className="dash-stat"><span>{spain ? "Next kick-off" : "Next kickoff"}</span><b className="num">{next ? countdown(next.ts) : "—"}</b><small>{next ? (spain ? `${next.home.abbr} v ${next.away.abbr}${next.tv ? ` · ${next.tv}` : ""}` : `${next.away.abbr} @ ${next.home.abbr} · ${next.tv ?? ""}`) : "No game scheduled"}</small></div>
      </div>

      <section className="dash-sec">
        <SectionHead
          title={spain ? "This round." : "This week."}
          note={college ? "Win odds on every game, from Kalshi or the betting line." : spain ? "Polymarket odds on every game: home win, draw, away win." : "Polymarket win odds on every game."}
          action={<a className="card-link" href={href("games")}>Full schedule</a>}
        />
        <GamesStrip games={games} />
      </section>

      {college ? (
      <section className="dash-sec">
        <SectionHead title="Player board." note="Each position's most valuable college players. Shade is the 24h change; ±3% is full colour." action={<a className="card-link" href={href("players")}>All players</a>} />
        <PlayerHeatmap markets={markets} />
      </section>
      ) : spain ? (
      <section className="dash-sec">
        <SectionHead title="Club board." note="The table, four places to a column. Shade is the 24h change; ±3% is full colour." action={<a className="card-link" href={href("franchises")}>All clubs</a>} />
        <ClubHeatmap markets={markets} />
      </section>
      ) : (
      <section className="dash-sec">
        <SectionHead title="Franchise board." note="Shade is the 24h change; ±3% is full colour." action={<a className="card-link" href={href("franchises")}>All franchises</a>} />
        <Heatmap />
      </section>
      )}

      <section className="dash-sec">
        <SectionHead title="Movers." note="Prices, fair value and funding over the last 24 hours." action={<a className="card-link" href={href("players")}>All players</a>} />
        <div className="grid-3">
          <MoverList title="Top gainers" rows={gainers} metric={(m) => <Change v={m.change24h} />} />
          <MoverList title="Top losers" rows={losers} metric={(m) => <Change v={m.change24h} />} />
          <MoverList
            title="Furthest from fair value"
            rows={edges}
            metric={(m) => <span className={`num ${m.mark >= m.anchor ? "up" : "down"}`} title="Positive: trading above the model's fair value">{pct(m.mark / m.anchor - 1)} vs fair</span>}
          />
          <MoverList
            title="Funding extremes, annualised"
            rows={fundingHot}
            metric={(m) => (
              <span className={`num ${m.funding.predicted >= 0 ? "down" : "up"}`} title={`${rate(m.funding.predicted)} per ${intervalLabel(m.funding.intervalSecs)}`}>
                {pct(annualized(m.funding.predicted, m.funding.intervalSecs), 1)} {m.funding.predicted >= 0 ? "longs pay" : "shorts pay"}
              </span>
            )}
          />
          <MoverList title="Injury watch" rows={hurt} metric={(m) => <StatusPill status={m.status} />} empty="Every listed starter is active" />
          <div className="card dash-list">
            <h3>Liquidations</h3>
            <div>
              {meta.liquidations.length === 0 && <Empty title="No liquidations yet">Positions under maintenance margin close here and pass to the insurance fund.</Empty>}
              {meta.liquidations.slice(0, 5).map((l, i) => (
                <a key={`${l.ts}-${i}`} href={href("trade", l.market)} className="list-row">
                  <span>
                    <b>{l.market}</b> <span className={l.side === "long" ? "up" : "down"}>{l.side}</span>
                    <br />
                    <small className="dim">{timeAgo(l.ts)}</small>
                  </span>
                  <span className="list-row-end">
                    <b className="num">{compactUsd(l.notional)}</b>
                    <small className="num dim">@ {num(l.price).toFixed(2)}</small>
                  </span>
                </a>
              ))}
            </div>
          </div>
        </div>
      </section>
    </div>
  );
}
