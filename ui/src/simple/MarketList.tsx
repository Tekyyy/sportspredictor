import { useAtomValue } from "jotai";
import { memo, useMemo, useState } from "react";
import type { MarketSummary } from "../api/types";
import { PlayerMark, TeamMark } from "../components/common";
import { SearchIcon } from "../components/icons";
import { pct, tone, valuation } from "../lib/format";
import { leagueAtom, marketMapAtom, marketsAtom } from "../state/atoms";
import { clubLine, useTeamsOf } from "./parts";
import { simpleHref } from "./route";
import { marketsOf, searchMarkets } from "./search";

/** One row; redrawn only when its own price, change or place changes (Pro's list does the same). */
const Row = memo(
  function Row({ m, sub, current, onPick }: { m: MarketSummary; sub: string; current: boolean; onPick?: () => void }) {
    return (
      <li>
        <a href={simpleHref("trade", m.symbol)} aria-current={current ? "page" : undefined} onClick={onPick}>
          {m.kind === "team" ? <TeamMark abbr={m.team || m.symbol} size={36} league={m.league} /> : <PlayerMark name={m.name} team={m.team} src={m.image} size={34} league={m.league} />}
          <span className="s-mlist__name">
            <b>{m.name}</b>
            <small>{sub}</small>
          </span>
          <span className="s-mlist__px">
            <b>{valuation(m, m.mark)}</b>
            <small className={tone(parseFloat((m.change24h * 100).toFixed(2)))}>{pct(m.change24h)}</small>
          </span>
        </a>
      </li>
    );
  },
  (a, b) => a.m.mark === b.m.mark && a.m.change24h === b.m.change24h && a.m.name === b.m.name && a.sub === b.sub && a.current === b.current && a.onPick === b.onPick,
);

/** Every market you can trade, beside the trade page: Franchises or Players, with a search. */
export function MarketList({ current, onPick }: { current: string; onPick?: () => void }) {
  const all = useAtomValue(marketsAtom);
  const map = useAtomValue(marketMapAtom);
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const teams = useTeamsOf(league);
  const markets = useMemo(() => marketsOf(all, league), [all, league]);
  // college lists players only
  const [picked, setKind] = useState<"team" | "player">(map.get(current)?.kind ?? "team");
  const kind = college ? "player" : picked;
  const [query, setQuery] = useState("");

  const { list, other } = useMemo(() => {
    const words = (abbr: string) => {
      const t = teams[abbr]?.team;
      return t ? [t.name, t.short, t.location] : [];
    };
    const found = searchMarkets(markets, words, kind, query);
    return college ? { ...found, other: 0 } : found;
  }, [markets, teams, kind, query, college]);

  return (
    <div className="s-card s-mlist">
      {!college && (
      <div className="s-seg s-mlist__tabs" role="group" aria-label="Show">
        <button type="button" aria-pressed={kind === "team"} onClick={() => setKind("team")}>
          {spain ? "Clubs" : "Franchises"}
        </button>
        <button type="button" aria-pressed={kind === "player"} onClick={() => setKind("player")}>
          Players
        </button>
      </div>
      )}
      <label className="s-search s-mlist__search">
        <SearchIcon className="icon s-search__icon" />
        <span className="s-sr">Search markets</span>
        <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={kind === "team" ? (spain ? "Search clubs" : "Search teams") : "Search players"} autoComplete="off" />
      </label>
      <ul className="s-mlist__rows">
        {list.map((x) => (
          <Row key={x.symbol} m={x} sub={x.kind === "team" ? (spain ? clubLine(teams[x.team]) : (teams[x.symbol]?.record ?? "Team")) : `${x.pos ?? ""} · ${teams[x.team]?.team.short ?? x.team}`} current={x.symbol === current} onPick={onPick} />
        ))}
        {list.length === 0 && (
          <li className="s-mlist__none">
            {other > 0 ? (
              <button type="button" className="s-textbtn" onClick={() => setKind(kind === "team" ? "player" : "team")}>
                {other} {kind === "team" ? (other === 1 ? "player matches" : "players match") : other === 1 ? (spain ? "club matches" : "team matches") : spain ? "clubs match" : "teams match"}. Show {kind === "team" ? "players" : spain ? "clubs" : "franchises"}
              </button>
            ) : (
              <span className="s-muted">Nothing matches “{query.trim()}”.</span>
            )}
          </li>
        )}
      </ul>
    </div>
  );
}
