import { useAtomValue } from "jotai";
import { AreaSeries, ColorType, CrosshairMode, createChart, type UTCTimestamp } from "lightweight-charts";
import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api/client";
import type { Game, GameDetail, Venue, VenueMarket } from "../api/types";
import { PlayerMark, TeamMark } from "../components/common";
import { ArrowLeftIcon, ExternalIcon } from "../components/icons";
import { compactUsd, timeAgo, valuation, visibleTeamColor } from "../lib/format";
import { leagueAtom, marketMapAtom, marketsAtom, themeAtom } from "../state/atoms";
import { wholePercents } from "./calc";
import { spreadText, totalText, venueVolume, winSplit } from "./game";
import { TodayChange, useTeamsOf } from "./parts";
import { leagueParam, simpleHref, type League } from "./route";
import { rgba } from "./SimpleChart";

const VENUES: Venue[] = ["polymarket", "kalshi"];
const VENUE_NAME: Record<Venue, string> = { polymarket: "Polymarket", kalshi: "Kalshi" };
const PLAYERS_SHOWN = 8;

const pctOf = (p: number | null | undefined) => (p === null || p === undefined ? "—" : `${Math.round(p * 100)}%`);
const cents = (p: number | null | undefined) => (p === null || p === undefined ? "—" : `${Math.round(p * 100)}¢`);
const when = (g: Game) => {
  if (g.state === "in") return g.shortDetail;
  if (g.state === "post") return "Final";
  const d = new Date(g.ts * 1000);
  return `${d.toLocaleDateString("en-US", { weekday: "short", month: "short", day: "numeric" })} · ${d.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" })}`;
};

/** The venue last picked, per league: college leads with Kalshi (Polymarket rarely lists college games). */
const venueKey = (league: League) => (league === "pro" ? "gridiron.venue" : `gridiron.venue.${league}`);
function readVenue(league: League): Venue {
  const fallback: Venue = league === "college" ? "kalshi" : "polymarket";
  try {
    const v = localStorage.getItem(venueKey(league));
    return v === "kalshi" || v === "polymarket" ? v : fallback;
  } catch {
    return fallback;
  }
}

/** The home side's chance to win over the past week, 0–100%. */
function OddsChart({ history, color }: { history: [number, number][]; color: string }) {
  const host = useRef<HTMLDivElement>(null);
  const theme = useAtomValue(themeAtom);
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const css = getComputedStyle(el);
    const v = (n: string) => css.getPropertyValue(n).trim();
    const line = /^#[0-9a-f]{6}$/i.test(color) ? color : v("--s-accent");
    const c = createChart(el, {
      autoSize: true,
      layout: { background: { type: ColorType.Solid, color: "transparent" }, textColor: v("--s-muted"), fontFamily: v("--s-font"), fontSize: 12, attributionLogo: false },
      grid: { vertLines: { visible: false }, horzLines: { visible: false } },
      rightPriceScale: { borderVisible: false, scaleMargins: { top: 0.12, bottom: 0.06 } },
      timeScale: { borderVisible: false, timeVisible: true, secondsVisible: false, fixLeftEdge: true, fixRightEdge: true },
      crosshair: {
        mode: CrosshairMode.Magnet,
        vertLine: { color: v("--s-line-strong"), labelBackgroundColor: v("--s-surface-2") },
        horzLine: { visible: false, labelVisible: true, labelBackgroundColor: v("--s-surface-2") },
      },
      handleScroll: false,
      handleScale: false,
      localization: { priceFormatter: (p: number) => `${p.toFixed(0)}%` },
    });
    const s = c.addSeries(AreaSeries, { lineColor: line, lineWidth: 2, topColor: rgba(line, 0.22), bottomColor: rgba(line, 0), priceLineVisible: false, lastValueVisible: true, crosshairMarkerRadius: 4 });
    const seen = new Set<number>();
    s.setData(
      history
        .filter(([t]) => (seen.has(t) ? false : (seen.add(t), true)))
        .sort((a, b) => a[0] - b[0])
        .map(([t, p]) => ({ time: t as UTCTimestamp, value: p * 100 })),
    );
    c.timeScale().fitContent();
    return () => c.remove();
  }, [history, color, theme]);
  return <div className="s-odds__plot" ref={host} />;
}

function Lines({ title, note, rows }: { title: string; note: string; rows: { label: string; p: number | null }[] }) {
  return (
    <section className="s-card s-lines">
      <h2 className="s-lines__title">{title}</h2>
      <p className="s-meta">{note}</p>
      {rows.length === 0 ? (
        <p className="s-muted s-lines__none">Not listed for this game yet.</p>
      ) : (
        <ul>
          {rows.map((r) => (
            <li key={r.label}>
              <span>{r.label}</span>
              <span className="s-lines__bar" aria-hidden="true">
                <i style={{ width: `${(r.p ?? 0) * 100}%` }} />
              </span>
              <b>{pctOf(r.p)}</b>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** One game's prediction markets (Polymarket or Kalshi), read-only, with both teams to trade here. */
export function GamePage({ id }: { id: string }) {
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const lq = leagueParam(league, "&").slice(1);
  const teams = useTeamsOf(league);
  const markets = useAtomValue(marketMapAtom);
  const all = useAtomValue(marketsAtom);
  const [detail, setDetail] = useState<GameDetail | null>(null);
  const [missing, setMissing] = useState(false);
  const [venue, setVenue] = useState<Venue>(() => readVenue(league));
  const [mkt, setMkt] = useState<VenueMarket | null>(null);
  const [mktError, setMktError] = useState(false);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let stop = false;
    setDetail(null);
    setMissing(false);
    const load = () =>
      api<GameDetail>(`/api/game/${encodeURIComponent(id)}${lq ? `?${lq}` : ""}`)
        .then((d) => !stop && setDetail(d))
        .catch(() => !stop && setMissing(true));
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
    setMktError(false);
    try {
      localStorage.setItem(venueKey(league), venue);
    } catch {
      /* the choice just isn't remembered */
    }
    const load = () =>
      api<VenueMarket>(`/api/game/${encodeURIComponent(id)}/markets?source=${venue}${lq ? `&${lq}` : ""}`)
        .then((m) => {
          if (stop) return;
          setMkt(m);
          setMktError(false);
        })
        .catch(() => !stop && setMktError(true))
        .finally(() => !stop && setLoading(false));
    load();
    const t = window.setInterval(load, 20_000);
    return () => {
      stop = true;
      window.clearInterval(t);
    };
  }, [id, venue, lq]);

  const g = detail?.game;
  const short = (abbr: string) => teams[abbr]?.team.short ?? abbr;
  const color = (abbr: string, fallback: string) => visibleTeamColor(teams[abbr]?.team.color, teams[abbr]?.team.altColor, fallback);
  const players = useMemo(() => {
    const by: Record<string, typeof all> = {};
    for (const m of all) if (m.kind === "player" && !m.delisted && m.team && (m.league ?? "pro") === league) (by[m.team] ??= []).push(m);
    for (const k in by) by[k].sort((a, b) => b.mark - a.mark);
    return by;
  }, [all, league]);

  const back = (
    <a className="s-back" href={simpleHref("games")}>
      <ArrowLeftIcon /> All games
    </a>
  );

  if (!g) {
    return (
      <div className="s-page s-gp">
        {back}
        {missing ? (
          <div className="s-empty s-card">
            <h3>We couldn't find this game</h3>
            <p>It may be from an earlier {spain ? "round" : "week"}. This {spain ? "round" : "week"}'s games are on the Games page.</p>
            <a className="s-btn s-btn--tonal" href={simpleHref("games")}>
              See this {spain ? "round" : "week"}'s games
            </a>
          </div>
        ) : (
          <div aria-busy="true">
            <span className="s-skel" style={{ height: 180 }} />
            <span className="s-skel" style={{ height: 360, marginTop: 24 }} />
          </div>
        )}
      </div>
    );
  }

  // soccer lists the home club first
  const away = { s: g.away, info: detail!.away, home: false };
  const home = { s: g.home, info: detail!.home, home: true };
  const sides = spain ? [home, away] : [away, home];
  const other: Venue = venue === "polymarket" ? "kalshi" : "polymarket";
  const draw = mkt?.draw ?? null;
  // three results (soccer) as whole percents adding up to 100, else the two sides
  const split: { away: number | null; home: number | null; draw: number | null } = (() => {
    if (!mkt) return { away: null, home: null, draw: null };
    if (draw && mkt.home.prob !== null && mkt.away.prob !== null && draw.prob !== null) {
      const [h, d, a] = wholePercents([mkt.home.prob, draw.prob, mkt.away.prob]);
      return { home: h, draw: d, away: a };
    }
    return { ...winSplit(mkt.away.prob, mkt.home.prob), draw: null };
  })();
  const homeName = short(g.home.abbr);
  const oddsSides = mkt ? (spain ? [{ side: mkt.home, p: split.home }, { side: mkt.away, p: split.away }] : [{ side: mkt.away, p: split.away }, { side: mkt.home, p: split.home }]) : [];

  return (
    <div className="s-page s-gp">
      {back}

      <section className={`s-card s-match${spain ? " s-match--home-first" : ""}${g.state === "in" ? " is-live" : ""}`} aria-label="Scoreboard">
        {sides.map(({ s, info, home }) => (
          <div key={s.abbr} className={`s-match__team ${home ? "is-home" : "is-away"}`}>
            <TeamMark abbr={s.abbr} size={56} league={league} />
            <b>{info.team?.name ?? s.abbr}</b>
            <small>
              {home ? "Home" : "Away"}
              {(info.record ?? s.record) ? ` · ${info.record ?? s.record}` : ""}
            </small>
            {g.state !== "pre" && <span className="s-match__score">{s.score ?? 0}</span>}
          </div>
        ))}
        <div className="s-match__mid">
          <b className={g.state === "in" ? "s-live" : undefined}>{when(g)}</b>
          {(g.tv || g.venue) && <small>{[g.tv, g.venue].filter(Boolean).join(" · ")}</small>}
          {g.situation && <small>{g.situation}</small>}
        </div>
      </section>

      <div className="s-venue">
        <div className="s-seg s-seg--sm" role="group" aria-label="Prediction market">
          {VENUES.map((v) => (
            <button key={v} type="button" aria-pressed={venue === v} onClick={() => setVenue(v)}>
              {VENUE_NAME[v]}
            </button>
          ))}
        </div>
        <p className="s-muted">Live odds from {VENUE_NAME[venue]}. Bets on the game itself are placed on {VENUE_NAME[venue]}.</p>
        {mkt && (
          <a className="s-btn s-btn--tonal s-btn--sm s-venue__out" href={mkt.url} target="_blank" rel="noopener noreferrer">
            Open on {VENUE_NAME[venue]} <ExternalIcon size={16} />
          </a>
        )}
      </div>

      <div className="s-gp__grid">
        <div className="s-gp__main">
          <section className="s-card s-odds" aria-labelledby="s-odds-h">
            <header className="s-odds__head">
              <h2 className="s-h3" id="s-odds-h">
                {split.draw !== null ? "Home, draw or away" : "Who wins"}
              </h2>
              {mkt && <span className="s-meta">Updated {timeAgo(mkt.updatedTs)}</span>}
            </header>
            {loading && !mkt ? (
              <span className="s-skel" style={{ height: 300 }} />
            ) : mktError || !mkt ? (
              <div className="s-odds__none">
                <h3>{VENUE_NAME[venue]} doesn't list this game right now</h3>
                <p className="s-muted">It may have finished, or the market isn't open yet.</p>
                <button type="button" className="s-btn s-btn--tonal" onClick={() => setVenue(other)}>
                  Show {VENUE_NAME[other]} instead
                </button>
              </div>
            ) : (
              <>
                <div className={`s-odds__sides${draw ? " s-odds__sides--three" : ""}`}>
                  {oddsSides.map(({ side, p }, i) => (
                    <div key={side.abbr} className="s-odds__side" style={{ order: i * 2 }}>
                      <span className="s-odds__team">
                        <TeamMark abbr={side.abbr} size={36} league={league} />
                        {short(side.abbr)}
                      </span>
                      <b>{p === null ? "—" : `${p}%`}</b>
                      <small>
                        Buy {cents(side.ask)} · Sell {cents(side.bid)}
                      </small>
                    </div>
                  ))}
                  {draw && (
                    <div className="s-odds__side s-odds__side--draw" style={{ order: 1 }}>
                      <span className="s-odds__team">Draw</span>
                      <b>{split.draw === null ? "—" : `${split.draw}%`}</b>
                      <small>
                        Buy {cents(draw.ask)} · Sell {cents(draw.bid)}
                      </small>
                    </div>
                  )}
                </div>
                {split.home !== null && (
                  <div className="s-winbar" aria-hidden="true">
                    {oddsSides.map(({ side, p }, i) => (
                      <span key={side.abbr} style={{ order: i * 2, width: `${p}%`, background: color(side.abbr, i === 0 ? "var(--s-muted)" : "var(--s-ink)") }} />
                    ))}
                    {split.draw !== null && <span className="s-winbar__draw" style={{ order: 1, width: `${split.draw}%` }} />}
                  </div>
                )}
                {mkt.history.length > 1 ? (
                  <div className="s-odds__chart">
                    <p className="s-meta">Chance the {homeName} win, past week</p>
                    <OddsChart history={mkt.history} color={color(mkt.home.abbr, "")} />
                  </div>
                ) : (
                  <p className="s-meta">No price history yet.</p>
                )}
                <dl className="s-factgrid">
                  <div>
                    <dt>Traded so far</dt>
                    <dd>{venueVolume(venue, mkt.volume, compactUsd)}</dd>
                  </div>
                  <div>
                    <dt>Traded today</dt>
                    <dd>{venueVolume(venue, mkt.volume24h, compactUsd)}</dd>
                  </div>
                  <div>
                    <dt>{venue === "kalshi" ? "Held by traders" : "Ready to trade"}</dt>
                    <dd>{venue === "kalshi" ? venueVolume(venue, mkt.openInterest, compactUsd) : mkt.liquidity === null ? "—" : compactUsd(mkt.liquidity)}</dd>
                  </div>
                </dl>
              </>
            )}
          </section>

          <section aria-labelledby="s-gp-trade-h">
            <h2 className="s-h3" id="s-gp-trade-h">
              Trade this game on Franchise
            </h2>
            <p className="s-muted s-gp__note">{college ? "Both schools' listed players move with the result." : spain ? "Both clubs and their players move with the result." : "Both teams and their players move with the result."}</p>
            <div className="s-gp__teams">
              {sides.map(({ s }) => {
                // a school has no market of its own; a pro franchise and a Spanish club do
                const fm = college ? undefined : markets.get(spain ? (teams[s.abbr]?.symbol ?? s.abbr) : s.abbr);
                const list = players[s.abbr] ?? [];
                return (
                  // three shared rows across both columns (franchise, players, "see all"), so the two
                  // columns line up whatever wraps; a missing piece keeps its row with an empty slot
                  <div key={s.abbr} className="s-gp__team">
                    {!college && !fm && <span className="s-gp__slot" />}
                    {fm && (
                      <a className="s-card s-card--link s-club" href={simpleHref("trade", fm.symbol)}>
                        <TeamMark abbr={fm.team || fm.symbol} size={36} league={league} />
                        <span>
                          <small>{spain ? "Club" : "Franchise"}</small>
                          <b>{fm.name}</b>
                        </span>
                        <span className="s-club__px">
                          <b>{valuation(fm, fm.mark)}</b>
                          <TodayChange v={fm.change24h} />
                        </span>
                      </a>
                    )}
                    {list.length === 0 && <span className="s-gp__slot" />}
                    {list.length > 0 && (
                      <div className="s-roster s-roster--one">
                        <ul className="s-card">
                          {list.slice(0, PLAYERS_SHOWN).map((p) => (
                            <li key={p.symbol}>
                              <a href={simpleHref("trade", p.symbol)}>
                                <PlayerMark name={p.name} team={p.team} src={p.image} size={32} league={league} />
                                <span className="s-roster__name">
                                  <b>{p.name}</b>
                                  <small>{p.pos}</small>
                                </span>
                                <span className="s-roster__px">
                                  <b>{valuation(p, p.mark)}</b>
                                  <TodayChange v={p.change24h} />
                                </span>
                              </a>
                            </li>
                          ))}
                        </ul>
                      </div>
                    )}
                    {list.length > PLAYERS_SHOWN ? (
                      <a className="s-textbtn s-gp__all" href={simpleHref("players", null, { team: s.abbr })}>
                        See all {list.length} {short(s.abbr)} players
                      </a>
                    ) : (
                      <span className="s-gp__slot" />
                    )}
                  </div>
                );
              })}
            </div>
          </section>
        </div>

        <aside className="s-gp__side">
          <Lines
            title={`${homeName} win, by source`}
            note="Each source's chance for the home team."
            rows={[
              { label: "Polymarket", p: g.polymarket?.homeProb ?? null },
              { label: "Kalshi", p: g.kalshi?.homeProb ?? null },
              // soccer has no point spread to turn into a win chance
              ...(spain ? [] : [{ label: "The betting line", p: detail!.homeImpliedWinProb }]),
            ]}
          />
          <Lines
            title="Winning margin"
            note={mkt ? `Chance of each result, from ${VENUE_NAME[venue]}.` : "From the prediction market above."}
            rows={(mkt?.spreads ?? []).map((r) => ({ label: spreadText(short(r.team), r.line), p: r.prob }))}
          />
          <Lines
            title={spain ? "Total goals" : "Total points"}
            note={mkt ? `Both ${spain ? "clubs' goals" : "teams' points"} together, from ${VENUE_NAME[venue]}.` : "From the prediction market above."}
            rows={(mkt?.totals ?? []).map((r) => ({ label: totalText(r.line, spain ? "goals" : "points"), p: r.over }))}
          />
        </aside>
      </div>
    </div>
  );
}
