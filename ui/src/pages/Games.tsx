import { useAtomValue } from "jotai";
import { useEffect, useMemo, useState } from "react";
import { api } from "../api/client";
import type { Game } from "../api/types";
import { Change, Empty, TeamMark } from "../components/common";
import { compactUsd, dayLabel, timeAgo, visibleTeamColor } from "../lib/format";
import { href, leagueAtom, leagueTeamsAtom, marketMapAtom } from "../state/atoms";
import { wholePercents } from "../simple/calc";
import { leagueParam } from "../simple/route";

interface GamesResp {
  season: number;
  week: number;
  scoresTs: number;
  source: string;
  games: { game: Game; homeImpliedWinProb: number | null }[];
}

type OddsSource = "polymarket" | "kalshi" | "live" | "spread";

interface GameOdds {
  homeP: number;
  /** soccer: the draw, and the away side's own price (else 1 − homeP) */
  drawP: number | null;
  awayP: number;
  source: OddsSource;
}

/** Each side's chance and where it comes from: Polymarket's moneyline first, Kalshi's for a
 *  soccer game Polymarket doesn't list, ESPN's live model during games, the spread before
 *  kickoff. A soccer game's three prices are scaled to add up to one. */
export function gameOdds(g: Game, implied: number | null): GameOdds | null {
  const three = (h: number, a: number, d: number, source: OddsSource): GameOdds => {
    const t = h + a + d || 1;
    return { homeP: h / t, awayP: a / t, drawP: d / t, source };
  };
  const pm = g.polymarket;
  if (pm) return pm.drawProb != null ? three(pm.homeProb, pm.awayProb, pm.drawProb, "polymarket") : { homeP: pm.homeProb, awayP: 1 - pm.homeProb, drawP: null, source: "polymarket" };
  if (g.kalshi?.drawProb != null) return three(g.kalshi.homeProb, g.kalshi.awayProb, g.kalshi.drawProb, "kalshi");
  if (g.state === "in" && g.homeWinProb !== null) return { homeP: g.homeWinProb, awayP: 1 - g.homeWinProb, drawP: null, source: "live" };
  if (implied !== null) return { homeP: implied, awayP: 1 - implied, drawP: null, source: "spread" };
  return null;
}

const SOURCE_LABEL: Record<OddsSource, string> = {
  polymarket: "Polymarket moneyline",
  kalshi: "Kalshi",
  live: "ESPN live win probability",
  spread: "implied by the spread",
};

function WinBar({ home, away, odds }: { home: string; away: string; odds: GameOdds }) {
  const teams = useAtomValue(leagueTeamsAtom);
  const hc = visibleTeamColor(teams[home]?.team.color, teams[home]?.team.altColor, "var(--series-1)");
  const ac = visibleTeamColor(teams[away]?.team.color, teams[away]?.team.altColor, "var(--series-2)");
  const { homeP, source } = odds;
  if (odds.drawP !== null) {
    // soccer: home first, the draw in the middle, in whole percents adding up to 100
    const [h, d, a] = wholePercents([odds.homeP, odds.drawP, odds.awayP]);
    return (
      <div className="winbar" aria-label={`Result odds (${SOURCE_LABEL[source]}): ${home} ${h}%, draw ${d}%, ${away} ${a}%`}>
        <div className="winbar-track">
          <span style={{ width: `${odds.homeP * 100}%`, background: hc }} />
          <span className="winbar-draw" style={{ width: `${odds.drawP * 100}%` }} />
          <span style={{ width: `${odds.awayP * 100}%`, background: ac }} />
        </div>
        <div className="winbar-labels num">
          <span>{home} {h}%</span>
          <span className="dim">Draw {d}% · {SOURCE_LABEL[source]}</span>
          <span>{a}% {away}</span>
        </div>
      </div>
    );
  }
  return (
    <div className="winbar" aria-label={`Win probability (${SOURCE_LABEL[source]}): ${away} ${(100 - homeP * 100).toFixed(0)}%, ${home} ${(homeP * 100).toFixed(0)}%`}>
      <div className="winbar-track">
        <span style={{ width: `${(1 - homeP) * 100}%`, background: ac }} />
        <span style={{ width: `${homeP * 100}%`, background: hc }} />
      </div>
      <div className="winbar-labels num">
        <span>{away} {((1 - homeP) * 100).toFixed(0)}%</span>
        <span className="dim">{SOURCE_LABEL[source]}</span>
        <span>{(homeP * 100).toFixed(0)}% {home}</span>
      </div>
    </div>
  );
}

const cents = (p: number) => `${(p * 100).toFixed(p < 0.1 || p > 0.9 ? 1 : 0)}¢`;

function GameCard({ g, implied }: { g: Game; implied: number | null }) {
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const teams = useAtomValue(leagueTeamsAtom);
  const markets = useAtomValue(marketMapAtom);
  const odds = gameOdds(g, implied);
  const pm = g.polymarket;
  const winner = g.state === "post" && g.home.score !== null && g.away.score !== null ? (g.home.score > g.away.score ? g.home.abbr : g.away.score > g.home.score ? g.away.abbr : null) : null;

  return (
    <article
      className={`card game${g.state === "in" ? " is-live" : ""}`}
      onClick={(e) => {
        if ((e.target as Element).closest("a,button")) return;
        location.hash = href("games", g.id);
      }}
      aria-label={`${g.away.abbr} at ${g.home.abbr}: open the market`}
    >
      <header className="game-h">
        <span className="game-h-left">
          {g.state === "in" ? <span className="pill live">{g.shortDetail}</span> : g.state === "post" ? <b>{g.detail}</b> : <b>{new Date(g.ts * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}</b>}
          {pm && pm.volume > 0 && <span className="muted num">{compactUsd(pm.volume)} Vol</span>}
        </span>
        <span className="dim">{[g.tv, g.venue].filter(Boolean).join(" · ")}</span>
      </header>
      <div className="game-teams">
        {(spain ? [g.home, g.away] : [g.away, g.home]).map((s) => {
          const t = teams[s.abbr];
          const isHome = s === g.home;
          // a school has no market; a pro franchise and a Spanish club do
          const m = college ? undefined : markets.get(spain ? (t?.symbol ?? s.abbr) : s.abbr);
          const lost = winner && winner !== s.abbr;
          const p = odds && odds.source === "polymarket" ? (isHome ? odds.homeP : odds.awayP) : null;
          return (
            <div key={s.abbr} className={`game-team${lost ? " lost" : ""}`}>
              <TeamMark abbr={s.abbr} size={40} league={league} />
              <div className="game-team-name">
                <b>{t?.team.short ?? s.abbr} <span className="dim num game-rec">{s.record ?? t?.record ?? ""}</span></b>
                <small>{t?.team.location ?? ""} · {isHome ? "home" : "away"}</small>
              </div>
              {g.state !== "pre" && <span className="game-score num">{s.score ?? 0}</span>}
              {p !== null && (
                <span className="poly-chip num" title={`Polymarket: ${t?.team.short ?? s.abbr} to win at ${cents(p)}`}>
                  {(p * 100).toFixed(0)}%
                </span>
              )}
              {m && (
                <a className="game-perp" href={href("trade", m.symbol)} title={`Trade the ${t?.team.short ?? s.abbr} ${spain ? "club" : "franchise"}`}>
                  <b className="num">${m.mark.toFixed(2)}B</b>
                  <Change v={m.change24h} />
                </a>
              )}
            </div>
          );
        })}
      </div>
      {odds && <WinBar home={g.home.abbr} away={g.away.abbr} odds={odds} />}
      <footer className="game-f">
        <span className="dim">
          {pm && <>Polymarket {(pm.homeProb * 100).toFixed(0)}% {g.home.abbr}</>}
          {pm && g.kalshi && " · "}
          {g.kalshi && <>Kalshi {(g.kalshi.homeProb * 100).toFixed(0)}% {g.home.abbr}</>}
          {!pm && !g.kalshi && (g.spreadText ? `Line ${g.spreadText}` : "No line yet")}
          {g.situation ? ` · ${g.situation}` : ""}
        </span>
        <a className="card-link" href={href("games", g.id)}>
          Open market →
        </a>
      </footer>
    </article>
  );
}

export function GamesPage() {
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const [data, setData] = useState<GamesResp | null>(null);
  const [week, setWeek] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const load = () =>
      api<GamesResp>(`/api/games${leagueParam(league)}`)
        .then((r) => {
          setData(r);
          setError(null);
        })
        .catch((e) => setError((e as Error).message));
    load();
    const id = window.setInterval(load, 30_000);
    return () => window.clearInterval(id);
  }, [league]);

  const weeks = useMemo(() => [...new Set((data?.games ?? []).map((g) => g.game.week))].sort((a, b) => a - b), [data]);
  const current = useMemo(() => {
    if (!data) return null;
    const upcoming = data.games.find((g) => g.game.state !== "post");
    return upcoming?.game.week ?? data.week;
  }, [data]);
  const shown = week ?? current;
  const games = (data?.games ?? []).filter((g) => g.game.week === shown);
  const byDay = useMemo(() => {
    const out: { day: string; items: typeof games }[] = [];
    for (const g of games) {
      const day = dayLabel(g.game.ts);
      const last = out[out.length - 1];
      if (last && last.day === day) last.items.push(g);
      else out.push({ day, items: [g] });
    }
    return out;
  }, [games]);
  const live = (data?.games ?? []).filter((g) => g.game.state === "in").length;

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Games</h1>
          <p>
            {college
              ? "Win odds from Kalshi, Polymarket when it lists the game, or the betting line. Players reprice about 15 minutes after the final whistle."
              : spain
                ? "Result odds (home win, draw, away win) from Polymarket, or Kalshi where Polymarket doesn't list the game; they also feed each club's live fair value during the game. Players reprice about 15 minutes after the final whistle."
              : "Win odds from Polymarket's moneyline, which also feeds each franchise's live fair value during the game. Players reprice about 15 minutes after the final whistle."}
            {data && ` Scores updated ${timeAgo(data.scoresTs)}.`}
          </p>
        </div>
        {live > 0 && <span className="pill live">{live} live</span>}
      </div>
      {weeks.length > 0 && (
        <div className="week-picker" role="group" aria-label={spain ? "Round" : "Week"}>
          {weeks.map((w) => (
            <button key={w} className="btn btn-sm" onClick={() => setWeek(w)} aria-pressed={w === shown}>
              {spain ? "Rd" : "Wk"} {w}
              {w === current ? " · now" : ""}
            </button>
          ))}
        </div>
      )}
      {error && <div className="card"><Empty title="Can't load the schedule right now">{error}</Empty></div>}
      {!data && !error && (
        <div className="games-grid">
          {[0, 1, 2, 3].map((i) => (
            <div key={i} className="card" style={{ height: 210, padding: 16 }}>
              <div className="skeleton" style={{ height: "100%" }} />
            </div>
          ))}
        </div>
      )}
      {data && games.length === 0 && <div className="card"><Empty title={`No games in ${spain ? "round" : "week"} ${shown}`} /></div>}
      {byDay.map((d) => (
        <section key={d.day} className="game-day">
          <h2 className="day-h">{d.day}</h2>
          <div className="games-grid">
            {d.items.map((g) => (
              <GameCard key={g.game.id} g={g.game} implied={g.homeImpliedWinProb} />
            ))}
          </div>
        </section>
      ))}
    </div>
  );
}
