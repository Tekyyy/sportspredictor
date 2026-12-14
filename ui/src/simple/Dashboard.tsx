import { useAtomValue, useSetAtom } from "jotai";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { api } from "../api/client";
import type { Game, MarketSummary } from "../api/types";
import { MarketIdent, StatusPill, TeamMark } from "../components/common";
import { countdown, num, pct, signedUsd, timeAgo, tone, usd, valuation } from "../lib/format";
import { authModalAtom, leagueAtom, marketsAtom, marketsMetaAtom, meAtom, tokenAtom } from "../state/atoms";
import { boardStats, collegeBoardStats, topPlayers } from "./calc";
import { winChance } from "./Games";
import { TodayChange, useIdentSub, useShortName, useTeamsOf } from "./parts";
import { LEAGUE_SHORT, leagueParam, simpleHref, tradeHref, type League } from "./route";
import { marketsOf } from "./search";

interface GameRow {
  game: Game;
  homeImpliedWinProb: number | null;
}
interface GamesResp {
  season: number;
  week: number;
  scoresTs: number;
  games: GameRow[];
}

const FIRST_STEP: Record<League, { title: string; body: string }> = {
  pro: { title: "Pick a team or a player", body: "Each team and starting player has a live price that moves with every game." },
  college: { title: "Pick a player", body: "Every starting quarterback, running back and receiver at 68 top schools has a live price that moves with every game." },
  spain: { title: "Pick a club or a player", body: "Each La Liga club and its regular starters have a live price that moves with every result." },
};
const STEPS = [
  { title: "Go long or short", body: "Go long if you think the value will rise, short if you think it will fall." },
  { title: "Close when you like", body: "There's no end date. Hold it for a day or the whole season." },
];

function AccountCard({ league }: { league: League }) {
  const me = useAtomValue(meAtom);
  const token = useAtomValue(tokenAtom);
  const markets = useAtomValue(marketsAtom);

  if (!token) {
    return (
      <div className="s-card s-acct">
        <p className="s-acct__label">How it works</p>
        <ol className="s-acct__steps">
          {[FIRST_STEP[league], ...STEPS].map((s, i) => (
            <li key={s.title}>
              <span className="s-steps__n">{i + 1}</span>
              <span>
                <b>{s.title}</b>
                <small>{s.body}</small>
              </span>
            </li>
          ))}
        </ol>
      </div>
    );
  }
  if (!me) {
    return (
      <div className="s-card s-acct" aria-busy="true">
        <span className="s-skel" style={{ width: 120, height: 16 }} />
        <span className="s-skel" style={{ width: 220, height: 44, marginTop: 12 }} />
      </div>
    );
  }

  const pnl = num(me.pnl);
  const holdings = [...me.positions].sort((a, b) => Math.abs(num(b.notional)) - Math.abs(num(a.notional)));
  const names = new Map(markets.map((m) => [m.symbol, m.name]));
  const leagueOf = new Map(markets.map((m) => [m.symbol, m.league ?? "pro"] as const));
  return (
    <div className="s-card s-acct">
      <div className="s-acct__head">
        <p className="s-acct__label">Your account</p>
        <a className="s-link" href={simpleHref("portfolio")}>
          See your portfolio
        </a>
      </div>
      <p className="s-acct__value">{usd(me.equity)}</p>
      <p className={`s-acct__pnl ${tone(pnl)}`}>{signedUsd(pnl)} all time</p>
      <dl className="s-acct__stats">
        <div>
          <dt>Available</dt>
          <dd>{usd(me.freeCollateral, 0)}</dd>
        </div>
        <div>
          <dt>Open gain or loss</dt>
          <dd className={tone(num(me.upnl))}>{signedUsd(me.upnl)}</dd>
        </div>
        <div>
          <dt>Holdings</dt>
          <dd>{me.positions.length}</dd>
        </div>
      </dl>
      {holdings.length > 0 ? (
        <ul className="s-acct__list">
          {holdings.slice(0, 3).map((p) => (
            <li key={p.market}>
              <a href={tradeHref(p.market, leagueOf.get(p.market) ?? "pro")}>
                <span>
                  <b>
                    {names.get(p.market) ?? p.name}
                    {(leagueOf.get(p.market) ?? "pro") !== "pro" && <span className="s-tag">{LEAGUE_SHORT[leagueOf.get(p.market) ?? "pro"]}</span>}
                  </b>
                  <small>
                    {num(p.size) > 0 ? "Long" : "Short"} · {p.leverage}×
                  </small>
                </span>
                <span className={tone(num(p.upnl))}>{signedUsd(p.upnl)}</span>
              </a>
            </li>
          ))}
        </ul>
      ) : (
        <p className="s-muted s-acct__none">You don't hold anything yet.</p>
      )}
    </div>
  );
}

function Stat({ label, value, note }: { label: string; value: ReactNode; note: ReactNode }) {
  return (
    <div className="s-stat">
      <span>{label}</span>
      <b>{value}</b>
      <small>{note}</small>
    </div>
  );
}

function GameTile({ g, implied, league }: { g: Game; implied: number | null; league: League }) {
  const teams = useTeamsOf(league);
  const odds = winChance(g, implied);
  const home = odds ? odds.pct.home : null;
  const away = odds ? odds.pct.away : null;
  const draw = odds?.pct.draw ?? null;
  const time = g.state === "in" ? `Live · ${g.shortDetail}` : new Date(g.ts * 1000).toLocaleString("en-US", { weekday: "short", hour: "numeric", minute: "2-digit" });
  const when = draw !== null && g.state !== "in" ? `${time} · Draw ${draw}%` : time;
  const side = (abbr: string, p: number | null, score: number | null) => (
    <span className="s-gtile__team">
      <TeamMark abbr={abbr} size={36} league={league} />
      <b>{teams[abbr]?.team.short ?? abbr}</b>
      <span>{g.state === "in" && score !== null ? score : p !== null ? `${p}%` : ""}</span>
    </span>
  );
  return (
    <a className={`s-card s-card--link s-gtile${g.state === "in" ? " is-live" : ""}`} href={simpleHref("games", g.id)}>
      <span className={g.state === "in" ? "s-live s-gtile__when" : "s-gtile__when"}>{when}</span>
      {league === "spain" ? (
        <>
          {side(g.home.abbr, home, g.home.score)}
          {side(g.away.abbr, away, g.away.score)}
        </>
      ) : (
        <>
          {side(g.away.abbr, away, g.away.score)}
          {side(g.home.abbr, home, g.home.score)}
        </>
      )}
    </a>
  );
}

function heat(change: number): string {
  const k = Math.min(1, Math.abs(change) / 0.03);
  const pctMix = Math.round(8 + k * 42);
  return change === 0 ? "var(--s-surface)" : `color-mix(in oklab, var(${change > 0 ? "--s-up" : "--s-down"}) ${pctMix}%, var(--s-surface))`;
}

function Board({ teams }: { teams: MarketSummary[] }) {
  const short = useShortName();
  return (
    <div className="s-board">
      {teams.map((m) => (
        <a key={m.symbol} href={simpleHref("trade", m.symbol)} className="s-board__tile" style={{ background: heat(m.change24h) }} title={`${m.name}: ${valuation(m, m.mark)}, ${pct(m.change24h)} today`}>
          <span className="s-board__abbr">{m.kind === "team" ? m.symbol : short(m)}</span>
          <b>{valuation(m, m.mark)}</b>
          <small className={tone(parseFloat((m.change24h * 100).toFixed(2)))}>{pct(m.change24h)}</small>
        </a>
      ))}
    </div>
  );
}

function MoverList({ title, rows, metric, empty }: { title: string; rows: MarketSummary[]; metric: (m: MarketSummary) => ReactNode; empty: string }) {
  const sub = useIdentSub();
  return (
    <div className="s-card s-movers">
      <h3>{title}</h3>
      {rows.length === 0 ? (
        <p className="s-muted">{empty}</p>
      ) : (
        <ul>
          {rows.map((m) => (
            <li key={m.symbol}>
              <a href={simpleHref("trade", m.symbol)}>
                <MarketIdent m={m} size={32} sub={sub(m)} />
                <span className="s-movers__metric">{metric(m)}</span>
              </a>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function Dashboard() {
  const markets = useAtomValue(marketsAtom);
  const meta = useAtomValue(marketsMetaAtom);
  const token = useAtomValue(tokenAtom);
  const setAuth = useSetAtom(authModalAtom);
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const teamInfo = useTeamsOf(league);
  const [resp, setResp] = useState<GamesResp | null>(null);
  const games = resp?.games ?? [];

  useEffect(() => {
    let stop = false;
    setResp(null);
    const load = () =>
      api<GamesResp>(`/api/games${leagueParam(league)}`)
        .then((r) => !stop && setResp(r))
        .catch(() => undefined);
    load();
    const id = window.setInterval(load, 60_000);
    return () => {
      stop = true;
      window.clearInterval(id);
    };
  }, [league]);

  const listed = useMemo(() => marketsOf(markets, league), [markets, league]);
  const stats = useMemo(() => boardStats(listed), [listed]);
  const cstats = useMemo(() => collegeBoardStats(listed), [listed]);
  const teams = useMemo(() => (college ? topPlayers(listed, 32) : listed.filter((m) => m.kind === "team").sort((a, b) => b.mark - a.mark)), [listed, college]);
  const byChange = useMemo(() => [...listed].sort((a, b) => b.change24h - a.change24h), [listed]);
  const gainers = byChange.slice(0, 5).filter((m) => m.change24h > 0);
  const losers = byChange.slice(-5).reverse().filter((m) => m.change24h < 0);
  const hurt = listed.filter((m) => m.kind === "player" && m.status !== "Active").sort((a, b) => b.mark - a.mark).slice(0, 5);
  const ahead = games.filter((x) => x.game.state !== "post").sort((a, b) => (a.game.state === "in" ? 0 : 1) - (b.game.state === "in" ? 0 : 1) || a.game.ts - b.game.ts);
  const next = ahead.find((x) => x.game.state === "pre")?.game;
  const live = ahead.filter((x) => x.game.state === "in").length;
  const loading = markets.length === 0;

  return (
    <div className="s-page s-dash">
      <section className="s-dash__hero">
        <div className="s-dash__intro">
          <p className="s-eyebrow">
            <i className={meta.feed?.source === "espn" ? "on" : undefined} />
            {college
              ? resp && resp.season
                ? `College ${resp.season} season · Week ${resp.week} · scores ${timeAgo(resp.scoresTs)}`
                : "Loading the season…"
              : spain
                ? resp && resp.season
                  ? `${resp.season}–${String((resp.season + 1) % 100).padStart(2, "0")} season · Round ${resp.week} · scores ${timeAgo(resp.scoresTs)}`
                  : "Loading the season…"
              : meta.feed
                ? `${meta.feed.season} season · Week ${meta.feed.week} · scores ${timeAgo(meta.feed.scoresTs)}`
                : "Loading the season…"}
          </p>
          <h1 className="s-h1 s-dash__title">{college ? "College board" : spain ? "La Liga board" : "League board"}</h1>
          <p className="s-lede">
            {spain
              ? token
                ? "Your account, this round's games and how every club and player moved today."
                : `All ${teams.length || 20} La Liga clubs and their ${stats.players ? `${stats.players} ` : ""}regular starters, priced live from results and stats. Go long or short on any of them.`
              : college
              ? token
                ? "Your account, this week's college games and how every player moved today."
                : `${cstats.players ? `All ${cstats.players} starting` : "The starting"} quarterbacks, running backs and receivers at the 68 biggest college programs, priced live from their stats. Go long or short on any of them.`
              : token
                ? "Your account, this week's games and how every team and player moved today."
                : `${stats.players ? `Every pro football team and all ${stats.players} starting players` : "Every pro football team and starting player"}, priced live from scores and stats. Go long or short on any of them.`}
          </p>
          <div className="s-actions">
            <a className="s-btn s-btn--primary s-btn--lg" href={simpleHref("trade")}>
              Start trading
            </a>
            {token ? (
              <a className="s-btn s-btn--tonal s-btn--lg" href={simpleHref("games")}>
                {spain ? "This round's games" : "This week's games"}
              </a>
            ) : (
              <button type="button" className="s-btn s-btn--tonal s-btn--lg" onClick={() => setAuth("waitlist")}>
                Join the waitlist
              </button>
            )}
          </div>
          {live > 0 && <p className="s-live s-dash__live">{live === 1 ? "1 game is live now" : `${live} games are live now`}</p>}
        </div>
        <AccountCard league={league} />
      </section>

      {college ? (
        <div className="s-stats">
          <Stat label="Average player" value={loading ? "—" : <TodayChange v={cstats.avgChange} />} note="The typical move today" />
          <Stat label="Player value" value={loading ? "—" : `$${cstats.total.toFixed(1)}M`} note="All college players together" />
          <Stat label="Players" value={loading ? "—" : String(cstats.players)} note="QBs, RBs and receivers at 68 schools" />
          <Stat
            label="Next kickoff"
            value={next ? countdown(next.ts) : "—"}
            note={next ? `${teamInfo[next.away.abbr]?.team.short ?? next.away.abbr} at ${teamInfo[next.home.abbr]?.team.short ?? next.home.abbr}${next.tv ? ` · ${next.tv}` : ""}` : "No game scheduled"}
          />
        </div>
      ) : spain ? (
        <div className="s-stats">
          <Stat label="Club index" value={loading ? "—" : `$${stats.index.toFixed(2)}B`} note={<><TodayChange v={stats.indexChange} /> · the average club</>} />
          <Stat label="Division value" value={loading ? "—" : `$${stats.leagueValue.toFixed(1)}B`} note={`All ${teams.length || 20} clubs together`} />
          <Stat label="Player market" value={loading ? "—" : `$${(stats.playerValue / 1000).toFixed(2)}B`} note={`${stats.players} regular starters`} />
          <Stat
            label="Next kick-off"
            value={next ? countdown(next.ts) : "—"}
            note={next ? `${teamInfo[next.home.abbr]?.team.short ?? next.home.abbr} v ${teamInfo[next.away.abbr]?.team.short ?? next.away.abbr}${next.tv ? ` · ${next.tv}` : ""}` : "No game scheduled"}
          />
        </div>
      ) : (
      <div className="s-stats">
        <Stat label="Franchise index" value={loading ? "—" : `$${stats.index.toFixed(2)}B`} note={<><TodayChange v={stats.indexChange} /> · the average team</>} />
        <Stat label="League value" value={loading ? "—" : `$${stats.leagueValue.toFixed(1)}B`} note={`All ${teams.length || 32} teams together`} />
        <Stat label="Player market" value={loading ? "—" : `$${(stats.playerValue / 1000).toFixed(2)}B`} note={`${stats.players} starting players`} />
        <Stat
          label="Next kickoff"
          value={next ? countdown(next.ts) : "—"}
          note={next ? `${teamInfo[next.away.abbr]?.team.short ?? next.away.abbr} at ${teamInfo[next.home.abbr]?.team.short ?? next.home.abbr}${next.tv ? ` · ${next.tv}` : ""}` : "No game scheduled"}
        />
      </div>
      )}

      <section className="s-section" aria-labelledby="s-week">
        <div className="s-section__head">
          <h2 className="s-h2" id="s-week">
            {spain ? "This round" : "This week"}
          </h2>
          <a className="s-link" href={simpleHref("games")}>
            Full schedule
          </a>
        </div>
        {ahead.length ? (
          <div className="s-gtiles">
            {ahead.slice(0, 8).map((x) => (
              <GameTile key={x.game.id} g={x.game} implied={x.homeImpliedWinProb} league={league} />
            ))}
          </div>
        ) : (
          <p className="s-muted">{resp ? `No more games this ${spain ? "round" : "week"}.` : "Loading the games…"}</p>
        )}
      </section>

      <section className="s-section" aria-labelledby="s-board">
        <div className="s-section__head">
          <h2 className="s-h2" id="s-board">
            {college ? "Player board" : spain ? "Club board" : "Franchise board"}
          </h2>
          <a className="s-link" href={simpleHref(college ? "players" : "franchises")}>
            {college ? "All players" : spain ? "All clubs" : "All franchises"}
          </a>
        </div>
        <p className="s-muted s-section__note">
          {college ? "The 32 most valuable college players. The colour shows today's move." : spain ? "Every club you can trade. The colour shows today's move." : "Every team you can trade. The colour shows today's move."}
        </p>
        {loading ? <span className="s-skel" style={{ height: 240 }} /> : <Board teams={teams} />}
      </section>

      <section className="s-section" aria-labelledby="s-moves">
        <div className="s-section__head">
          <h2 className="s-h2" id="s-moves">
            Today's moves
          </h2>
          <a className="s-link" href={simpleHref("players")}>
            All players
          </a>
        </div>
        <div className="s-movers-grid">
          <MoverList title="Top gainers" rows={gainers} metric={(m) => <TodayChange v={m.change24h} />} empty="Nothing is up today yet." />
          <MoverList title="Top losers" rows={losers} metric={(m) => <TodayChange v={m.change24h} />} empty="Nothing is down today yet." />
          <MoverList title="Injury watch" rows={hurt} metric={(m) => <StatusPill status={m.status} />} empty="Every listed starter is active." />
        </div>
      </section>
    </div>
  );
}
