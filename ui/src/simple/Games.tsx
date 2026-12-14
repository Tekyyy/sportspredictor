import { useAtomValue } from "jotai";
import { useEffect, useMemo, useState } from "react";
import { api } from "../api/client";
import type { Game } from "../api/types";
import { TeamMark } from "../components/common";
import { visibleTeamColor } from "../lib/format";
import { leagueAtom } from "../state/atoms";
import { wholePercents } from "./calc";
import { useTeamsOf } from "./parts";
import type { League } from "./route";
import { leagueParam, simpleHref } from "./route";

interface GamesResp {
  week: number;
  games: { game: Game; homeImpliedWinProb: number | null }[];
}

export interface Chances {
  home: number;
  away: number;
  /** soccer: the draw (null where a game can't end level) */
  draw: number | null;
  /** the same three as whole percents adding up to 100 */
  pct: { home: number; away: number; draw: number | null };
  source: string;
}

function chances(home: number, away: number, draw: number | null | undefined, source: string): Chances {
  const d = draw ?? null;
  if (d === null) {
    const [h, a] = wholePercents([home, 1 - home]);
    return { home, away: 1 - home, draw: null, pct: { home: h, away: a, draw: null }, source };
  }
  const [h, a, dr] = wholePercents([home, away, d]);
  const total = home + away + d || 1;
  return { home: home / total, away: away / total, draw: d / total, pct: { home: h, away: a, draw: dr }, source };
}

/** Each result's chance and who says so; null when nobody prices it yet. */
export function winChance(g: Game, implied: number | null): Chances | null {
  if (g.polymarket) return chances(g.polymarket.homeProb, g.polymarket.awayProb, g.polymarket.drawProb, "Polymarket");
  if (g.kalshi) return chances(g.kalshi.homeProb, g.kalshi.awayProb, g.kalshi.drawProb, "Kalshi");
  if (g.state === "in" && g.homeWinProb !== null) return chances(g.homeWinProb, 1 - g.homeWinProb, null, "ESPN's live model");
  if (implied !== null) return chances(implied, 1 - implied, null, "the betting line");
  return null;
}

const dayOf = (ts: number) => new Date(ts * 1000).toLocaleDateString("en-US", { weekday: "long", month: "long", day: "numeric" });
const timeOf = (ts: number) => new Date(ts * 1000).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });

function GameCard({ g, implied, league }: { g: Game; implied: number | null; league: League }) {
  const teams = useTeamsOf(league);
  const odds = g.state === "post" ? null : winChance(g, implied);
  const scored = g.state !== "pre" && g.home.score !== null && g.away.score !== null;
  const winner = g.state === "post" && scored ? (g.home.score! > g.away.score! ? g.home.abbr : g.away.score! > g.home.score! ? g.away.abbr : null) : null;
  // whole percents that add up to 100; soccer lists the home club first
  const away = { s: g.away, p: odds ? odds.pct.away : null, label: "Away" };
  const home = { s: g.home, p: odds ? odds.pct.home : null, label: "Home" };
  const sides = league === "spain" ? [home, away] : [away, home];
  const color = (abbr: string, fallback: string) => visibleTeamColor(teams[abbr]?.team.color, teams[abbr]?.team.altColor, fallback);

  return (
    <a className={`s-card s-card--link s-game${g.state === "in" ? " is-live" : ""}`} href={simpleHref("games", g.id)}>
      <header className="s-game__head">
        {g.state === "in" ? <span className="s-live">Live · {g.shortDetail}</span> : <span>{g.state === "post" ? "Final" : timeOf(g.ts)}</span>}
        {g.tv && <span className="s-muted">{g.tv}</span>}
      </header>
      <ul className="s-game__teams">
        {sides.map(({ s, p, label }) => {
          const t = teams[s.abbr]?.team;
          return (
            <li key={s.abbr} className={winner && winner !== s.abbr ? "is-lost" : undefined}>
              <span className="s-game__team">
                <TeamMark abbr={s.abbr} size={36} league={league} />
                <span>
                  <b>{t?.name ?? s.abbr}</b>
                  <small>{label}{s.record ? ` · ${s.record}` : ""}</small>
                </span>
              </span>
              {scored ? <b className="s-game__score">{s.score}</b> : p !== null ? <b className="s-game__pct">{p}%</b> : null}
            </li>
          );
        })}
      </ul>
      {odds ? (
        <div className="s-game__odds">
          <div className="s-winbar" aria-hidden="true">
            {sides.map(({ s }, i) => (
              <span key={s.abbr} style={{ order: i * 2, width: `${(s === g.home ? odds.home : odds.away) * 100}%`, background: color(s.abbr, i === 0 ? "var(--s-muted)" : "var(--s-ink)") }} />
            ))}
            {odds.draw !== null && <span className="s-winbar__draw" style={{ order: 1, width: `${odds.draw * 100}%` }} />}
          </div>
          <p className="s-meta">
            {odds.pct.draw !== null
              ? `${g.home.abbr} ${odds.pct.home}% · Draw ${odds.pct.draw}% · ${g.away.abbr} ${odds.pct.away}% · from ${odds.source}`
              : <>{scored && `${g.away.abbr} ${odds.pct.away}% · ${g.home.abbr} ${odds.pct.home}% · `}Chance to win, from {odds.source}</>}
          </p>
        </div>
      ) : (
        g.state !== "post" && <p className="s-meta">{g.spreadText ? `Betting line: ${g.spreadText}` : "No odds yet"}</p>
      )}
    </a>
  );
}

export function Games() {
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const [data, setData] = useState<GamesResp | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const load = () =>
      api<GamesResp>(`/api/games${leagueParam(league)}`)
        .then((r) => {
          setData(r);
          setFailed(false);
        })
        .catch(() => setFailed(true));
    setData(null);
    load();
    const id = window.setInterval(load, 30_000);
    return () => window.clearInterval(id);
  }, [league]);

  const { week, ahead, finals } = useMemo(() => {
    const all = data?.games ?? [];
    const week = all.find((x) => x.game.state !== "post")?.game.week ?? data?.week ?? null;
    const thisWeek = all.filter((x) => x.game.week === week);
    const ahead = thisWeek
      .filter((x) => x.game.state !== "post")
      .sort((a, b) => (a.game.state === "in" ? 0 : 1) - (b.game.state === "in" ? 0 : 1) || a.game.ts - b.game.ts);
    const days: { day: string; items: typeof ahead }[] = [];
    for (const x of ahead) {
      const day = x.game.state === "in" ? "Playing now" : dayOf(x.game.ts);
      const last = days[days.length - 1];
      if (last && last.day === day) last.items.push(x);
      else days.push({ day, items: [x] });
    }
    const finals = thisWeek.filter((x) => x.game.state === "post").sort((a, b) => b.game.ts - a.game.ts);
    return { week, ahead: days, finals };
  }, [data]);

  return (
    <div className="s-page">
      <h1 className="s-h1">Games{week ? ` · ${spain ? "Round" : "Week"} ${week}` : ""}</h1>
      <p className="s-lede">
        {college
          ? "This week's games for the 68 schools. Every game moves the price of the players in it. Tap a game to see its prediction markets and its players."
          : spain
            ? "This round's La Liga games. Every result moves both clubs and their players. Tap a game for its prediction markets: home win, draw or away win."
            : "Every game moves the price of both teams and their players. Tap a game to see its prediction markets and trade its teams."}
      </p>

      {!data ? (
        failed ? (
          <div className="s-empty s-card">
            <h3>We couldn't load the games</h3>
            <p>Check your connection. The page tries again every 30 seconds.</p>
          </div>
        ) : (
          <div className="s-grid s-grid--wide s-section">
            {Array.from({ length: 4 }, (_, i) => (
              <div key={i} className="s-card s-game" aria-hidden="true">
                <span className="s-skel" style={{ height: 120 }} />
              </div>
            ))}
          </div>
        )
      ) : (
        <>
          {ahead.length === 0 && (
            <div className="s-empty s-card s-section">
              <h3>No more games this {spain ? "round" : "week"}</h3>
              <p>{spain ? "The next round's games show up here once they're scheduled." : "Next week's games show up here once they're scheduled."}</p>
            </div>
          )}
          {ahead.map((d) => (
            <section key={d.day} className="s-section" aria-label={d.day}>
              <h2 className="s-h2 s-section__head">{d.day}</h2>
              <div className="s-grid s-grid--wide">
                {d.items.map((x) => (
                  <GameCard key={x.game.id} g={x.game} implied={x.homeImpliedWinProb} league={league} />
                ))}
              </div>
            </section>
          ))}
          {finals.length > 0 && (
            <section className="s-section" aria-labelledby="s-finals">
              <h2 className="s-h2 s-section__head" id="s-finals">
                Final scores
              </h2>
              <div className="s-grid s-grid--wide">
                {finals.map((x) => (
                  <GameCard key={x.game.id} g={x.game} implied={null} league={league} />
                ))}
              </div>
            </section>
          )}
        </>
      )}
    </div>
  );
}
