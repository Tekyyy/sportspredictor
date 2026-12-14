import { useAtomValue } from "jotai";
import { Fragment, memo, useCallback, useEffect, useMemo, useState, type KeyboardEvent } from "react";
import { api } from "../api/client";
import type { LeaderRow, MarketSummary, Pos } from "../api/types";
import { Change, Empty, MarketIdent, Sparkline, StatusPill, TeamBadge, TeamOptionMark } from "../components/common";
import { Dropdown } from "../components/Dropdown";
import { SearchIcon } from "../components/icons";
import { annualized, compactUsd, num, pct, signedUsd, tone, usd } from "../lib/format";
import { href, leagueAtom, leagueMarketsAtom, leagueTeamsAtom, meAtom, sparklinesAtom } from "../state/atoms";
import { ordinal } from "../lib/format";
import { MarketPeek, PeekCaret } from "../trade/MarketPeek";

type SortKey = { key: string; dir: 1 | -1 };

function useSort(initial: SortKey) {
  const [sort, setSort] = useState(initial);
  const th = (key: string, label: string, numeric = true) => (
    <th
      className={`sortable${numeric ? " num" : ""}`}
      aria-sort={sort.key === key ? (sort.dir === 1 ? "ascending" : "descending") : "none"}
      onClick={() => setSort((s) => ({ key, dir: s.key === key ? ((-s.dir) as 1 | -1) : -1 }))}
      tabIndex={0}
      onKeyDown={(e) => e.key === "Enter" && setSort((s) => ({ key, dir: s.key === key ? ((-s.dir) as 1 | -1) : -1 }))}
    >
      {label}
    </th>
  );
  return { sort, th };
}

/** One open row at a time: a click opens its drop-down, a second click closes it. */
function usePeek() {
  const [open, setOpen] = useState<string | null>(null);
  const toggle = useCallback((sym: string) => setOpen((o) => (o === sym ? null : sym)), []);
  const close = () => {
    if (open) document.getElementById(`row-${open}`)?.focus();
    setOpen(null);
  };
  return { open, toggle, close };
}

/** What a row needs to open and close from the keyboard as well as the mouse. */
function rowProps(sym: string, open: boolean, toggle: (s: string) => void) {
  return {
    id: `row-${sym}`,
    className: `clickable${open ? " open" : ""}`,
    tabIndex: 0,
    "aria-expanded": open,
    "aria-controls": open ? `peek-${sym}` : undefined,
    onClick: () => toggle(sym),
    onKeyDown: (e: KeyboardEvent<HTMLTableRowElement>) => {
      if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
      e.preventDefault();
      toggle(sym);
    },
  };
}

/** Memoised screener row: re-renders only when what it shows changes. */
const PlayerRow = memo(
  function PlayerRow({ m, spark, teamName, onTeam, open, onToggle }: { m: MarketSummary; spark: number[] | undefined; teamName: string; onTeam: (t: string) => void; open: boolean; onToggle: (s: string) => void }) {
    const prem = m.mark / m.anchor - 1;
    const ann = annualized(m.funding.predicted, m.funding.intervalSecs);
    return (
      <tr {...rowProps(m.symbol, open, onToggle)}>
        <td><MarketIdent m={m} size={32} sub={`${m.symbol} · ${m.pos}${m.slot ? ` (${m.slot})` : ""}`} /></td>
        <td>
          <button className="team-cell" onClick={(e) => { e.stopPropagation(); onTeam(m.team); }} title={`Show only ${teamName}`}>
            <TeamBadge abbr={m.team} size={22} league={m.league} />
          </button>
        </td>
        <td>{m.status === "Active" ? <span className="dim">Active</span> : <StatusPill status={m.status} />}</td>
        <td className="num">${m.anchor.toFixed(1)}M</td>
        <td className="num">${m.mark.toFixed(2)}M</td>
        <td className={`num ${tone(prem)}`}>{pct(prem)}</td>
        <td className="num"><Change v={m.change24h} /></td>
        <td><Sparkline data={spark} width={88} height={24} /></td>
        <td className={`num ${ann >= 0 ? "down" : "up"}`}>{pct(ann, 1)}</td>
        <td className="num">{compactUsd(m.openInterestUsd)}</td>
        <td className="num">{compactUsd(m.volume24h)}</td>
        <td className="caret-cell"><PeekCaret open={open} /></td>
      </tr>
    );
  },
  (a, b) =>
    a.open === b.open &&
    a.onToggle === b.onToggle &&
    a.spark === b.spark &&
    a.teamName === b.teamName &&
    a.m.mark.toFixed(3) === b.m.mark.toFixed(3) &&
    a.m.anchor.toFixed(2) === b.m.anchor.toFixed(2) &&
    a.m.change24h.toFixed(4) === b.m.change24h.toFixed(4) &&
    a.m.status === b.m.status &&
    a.m.funding.predicted === b.m.funding.predicted &&
    Math.round(a.m.openInterestUsd) === Math.round(b.m.openInterestUsd) &&
    Math.round(a.m.volume24h) === Math.round(b.m.volume24h) &&
    a.m.image === b.m.image,
);

export function PlayersPage() {
  const markets = useAtomValue(leagueMarketsAtom);
  const sparks = useAtomValue(sparklinesAtom);
  const teams = useAtomValue(leagueTeamsAtom);
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const [q, setQ] = useState("");
  const [pos, setPos] = useState<Pos | "ALL">("ALL");
  const [team, setTeam] = useState<string>("ALL");
  const teamOptions = useMemo(() => Object.values(teams).map((t) => t.team).sort((a, b) => a.name.localeCompare(b.name)), [teams]);
  const [hurtOnly, setHurtOnly] = useState(false);
  const { sort, th } = useSort({ key: "anchor", dir: -1 });
  const peek = usePeek();

  const rows = useMemo(() => {
    const needle = q.trim().toLowerCase();
    const val = (m: MarketSummary): number | string => {
      switch (sort.key) {
        case "name": return m.name;
        case "team": return m.team;
        case "mark": return m.mark;
        case "prem": return m.mark / m.anchor - 1;
        case "chg": return m.change24h;
        case "fund": return annualized(m.funding.predicted, m.funding.intervalSecs);
        case "oi": return m.openInterestUsd;
        case "vol": return m.volume24h;
        default: return m.anchor;
      }
    };
    return markets
      .filter((m) => m.kind === "player")
      .filter((m) => pos === "ALL" || m.pos === pos)
      .filter((m) => team === "ALL" || m.team === team)
      .filter((m) => !hurtOnly || m.status !== "Active")
      .filter((m) => !needle || m.name.toLowerCase().includes(needle) || m.symbol.toLowerCase().includes(needle) || m.team.toLowerCase() === needle)
      .sort((a, b) => {
        const x = val(a);
        const y = val(b);
        return (typeof x === "string" ? x.localeCompare(y as string) : x - (y as number)) * sort.dir;
      });
  }, [markets, q, pos, team, hurtOnly, sort]);

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Players</h1>
          <p>
            {college
              ? "Every starting quarterback, running back and receiver at the 68 biggest college programs. Fair value is a yearly endorsement value from production × availability, rebuilt after every game."
              : spain
                ? "Each La Liga club's usual starting eleven. Fair value is a transfer value: output (goals and assists, or the club's defence) × the club's size × share of starts × age × availability, rebuilt after every round."
                : "Every starter with box-score stats, offense and defense. Fair value is market salary × prime years left × availability, rebuilt after every game."}
          </p>
        </div>
      </div>
      <div className="card">
        <div className="filters">
          <label className="search" style={{ width: 320 }}>
            <SearchIcon />
            <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={college ? "Search a player or school (ALA)" : spain ? "Search a player or club (RMA)" : "Search a player or team (BUF)"} aria-label="Search players" />
          </label>
          <div className="seg" role="group" aria-label="Position">
            {(college ? (["ALL", "QB", "RB", "WR", "TE"] as const) : spain ? (["ALL", "FWD", "MID", "DEF", "GK"] as const) : (["ALL", "QB", "RB", "WR", "TE", "EDGE", "DL", "LB", "CB", "S"] as const)).map((p) => (
              <button key={p} aria-pressed={pos === p} onClick={() => setPos(p)}>{p === "ALL" ? "All" : p}</button>
            ))}
          </div>
          <Dropdown
            className="team-filter"
            label={college ? "School" : spain ? "Club" : "Team"}
            value={team}
            options={[
              { value: "ALL", label: college ? "All 68 schools" : spain ? `All ${teamOptions.length || 20} clubs` : "All 32 teams", sep: true },
              ...teamOptions.map((t) => ({ value: t.abbr, label: `${t.name} (${t.abbr})`, mark: <TeamOptionMark abbr={t.abbr} league={league} /> })),
            ]}
            onChange={setTeam}
          />
          <label className="check"><input type="checkbox" checked={hurtOnly} onChange={(e) => setHurtOnly(e.target.checked)} /> Injury designations only</label>
          <span className="dim" style={{ marginLeft: "auto" }}>{rows.length} players</span>
        </div>
        <div className="tbl-wrap" style={{ maxHeight: "calc(100vh - 260px)" }}>
          {rows.length === 0 ? (
            <Empty title="No players match those filters" action={<button className="btn" onClick={() => { setQ(""); setPos("ALL"); setTeam("ALL"); setHurtOnly(false); }}>Clear filters</button>} />
          ) : (
            <table className="tbl">
              <thead>
                <tr>
                  {th("name", "Player", false)}
                  {th("team", spain ? "Club" : "Team", false)}
                  <th>Status</th>
                  {th("anchor", "Fair value")}
                  {th("mark", "Mark")}
                  {th("prem", "vs fair")}
                  {th("chg", "24h")}
                  <th>24h trend</th>
                  {th("fund", "Funding (ann.)")}
                  {th("oi", "Open interest")}
                  {th("vol", "24h volume")}
                  <th aria-label="Details" />
                </tr>
              </thead>
              <tbody>
                {rows.map((m) => (
                  <Fragment key={m.symbol}>
                    <PlayerRow m={m} spark={sparks[m.symbol]} teamName={teams[m.team]?.team.name ?? m.team} onTeam={setTeam} open={peek.open === m.symbol} onToggle={peek.toggle} />
                    {peek.open === m.symbol && <MarketPeek m={m} cols={12} id={`peek-${m.symbol}`} onClose={peek.close} />}
                  </Fragment>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>
  );
}

export function FranchisesPage() {
  // the league on screen: pro franchises, or the Spanish clubs (a club's code is its team)
  const markets = useAtomValue(leagueMarketsAtom);
  const teams = useAtomValue(leagueTeamsAtom);
  const spain = useAtomValue(leagueAtom) === "spain";
  const sparks = useAtomValue(sparklinesAtom);
  const { sort, th } = useSort({ key: "anchor", dir: -1 });
  const peek = usePeek();

  const rows = useMemo(() => {
    const val = (m: MarketSummary): number | string => {
      const t = teams[m.team || m.symbol];
      switch (sort.key) {
        case "name": return m.name;
        case "base": return t?.team.base ?? 0;
        case "rec": return spain ? -(t?.standing?.seed ?? 99) : t?.standing ? t.standing.wins - t.standing.losses : 0;
        case "pd": return t?.standing?.pointDiff ?? 0;
        case "mark": return m.mark;
        case "prem": return m.mark / m.anchor - 1;
        case "chg": return m.change24h;
        case "fund": return m.funding.predicted;
        case "oi": return m.openInterestUsd;
        default: return m.anchor;
      }
    };
    return markets
      .filter((m) => m.kind === "team")
      .sort((a, b) => {
        const x = val(a);
        const y = val(b);
        return (typeof x === "string" ? x.localeCompare(y as string) : x - (y as number)) * sort.dir;
      });
  }, [markets, teams, sort, spain]);

  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>{spain ? "Clubs" : "Franchises"}</h1>
          <p>
            {spain
              ? `All ${markets.filter((m) => m.kind === "team").length || 20} La Liga clubs, each a perpetual on the whole club's value: the base valuation × (1 + form), where form blends points per game, goal difference, the run of form, the place in the table (Europe at the top, relegation at the bottom) and live odds, capped at ±8%.`
              : "All 32 teams, each a perpetual on the whole franchise's value: the base valuation × (1 + form), where form blends record, point differential, streak, playoff position and live win odds, capped at ±8%."}
          </p>
        </div>
      </div>
      <div className="card">
        <div className="tbl-wrap" style={{ maxHeight: "calc(100vh - 220px)" }}>
          <table className="tbl">
            <thead>
              <tr>
                {th("name", spain ? "Club" : "Franchise", false)}
                {th("rec", spain ? "Place" : "Record")}
                {th("pd", spain ? "Goal diff" : "Pt diff")}
                {th("base", "Base value")}
                {th("anchor", "Fair value")}
                {th("mark", "Mark")}
                {th("prem", "vs fair")}
                {th("chg", "24h")}
                <th>24h trend</th>
                {th("fund", "Funding / 8h")}
                {th("oi", "Open interest")}
                <th>Next</th>
                <th aria-label="Details" />
              </tr>
            </thead>
            <tbody>
              {rows.map((m) => {
                const code = m.team || m.symbol;
                const t = teams[code];
                const st = t?.standing;
                const prem = m.mark / m.anchor - 1;
                const ng = t?.nextGame;
                const opp = ng ? (ng.home.abbr === code ? `vs ${ng.away.abbr}` : `@ ${ng.home.abbr}`) : "—";
                const sub = spain ? `${m.symbol}${t?.record ? ` · ${t.record}` : ""}` : `${m.symbol}${st?.seed && st.seed <= 7 ? ` · ${st.conference} #${st.seed} seed` : ""}`;
                const open = peek.open === m.symbol;
                return (
                  <Fragment key={m.symbol}>
                  <tr {...rowProps(m.symbol, open, peek.toggle)}>
                    <td><MarketIdent m={m} size={28} sub={sub} /></td>
                    <td className="num">{spain ? (st?.seed ? <>{ordinal(st.seed)}<span className="dim"> · {t?.points ?? 0} pts</span></> : "—") : (t?.record ?? "—")}</td>
                    <td className={`num ${tone(st?.pointDiff ?? 0)}`}>{st ? (st.pointDiff > 0 ? "+" : "") + st.pointDiff : "—"}</td>
                    <td className="num dim">${t?.team.base.toFixed(2) ?? "—"}B</td>
                    <td className="num">${m.anchor.toFixed(3)}B</td>
                    <td className="num">${m.mark.toFixed(3)}B</td>
                    <td className={`num ${tone(prem)}`}>{pct(prem)}</td>
                    <td className="num"><Change v={m.change24h} /></td>
                    <td><Sparkline data={sparks[m.symbol]} width={80} height={22} /></td>
                    <td className={`num ${m.funding.predicted >= 0 ? "down" : "up"}`}>{pct(m.funding.predicted, 4)}</td>
                    <td className="num">{compactUsd(m.openInterestUsd)}</td>
                    <td className="dim">{opp}{m.gameWindow && <span className="pill live" style={{ marginLeft: 6 }}>Game day</span>}</td>
                    <td className="caret-cell"><PeekCaret open={open} /></td>
                  </tr>
                  {open && <MarketPeek m={m} cols={13} id={`peek-${m.symbol}`} onClose={peek.close} />}
                  </Fragment>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}

export function LeadersPage() {
  const me = useAtomValue(meAtom);
  const [rows, setRows] = useState<LeaderRow[] | null>(null);
  useEffect(() => {
    const load = () => api<{ rows: LeaderRow[] }>("/api/leaderboard").then((r) => setRows(r.rows)).catch(() => undefined);
    load();
    const id = window.setInterval(load, 15_000);
    return () => window.clearInterval(id);
  }, []);
  return (
    <div className="page">
      <div className="page-head">
        <div>
          <h1>Leaderboard</h1>
          <p>All-time PnL against deposits. Bots trade beside people, one style each: value, momentum, fader, noise, maker or whale.</p>
        </div>
      </div>
      <div className="card">
        <div className="tbl-wrap">
          {!rows ? (
            <div style={{ padding: 16, display: "grid", gap: 8 }}>{[0, 1, 2, 3, 4].map((i) => <div key={i} className="skeleton" style={{ height: 28 }} />)}</div>
          ) : (
            <table className="tbl">
              <thead>
                <tr><th>#</th><th>Trader</th><th>Style</th><th className="num">Equity</th><th className="num">PnL</th><th className="num">Return</th><th className="num">Positions</th><th>Largest position</th></tr>
              </thead>
              <tbody>
                {rows.map((r, i) => (
                  <tr key={r.username} style={me?.account.username === r.username ? { background: "var(--accent-soft)" } : undefined}>
                    <td className="num dim">{i + 1}</td>
                    <td><b>{r.username}</b>{me?.account.username === r.username && <span className="dim"> · you</span>}</td>
                    <td className="dim">{r.style ?? "—"}</td>
                    <td className="num">{usd(r.equity, 0)}</td>
                    <td className={`num ${tone(num(r.pnl))}`}>{signedUsd(r.pnl)}</td>
                    <td className={`num ${tone(r.pnlPct)}`}>{pct(r.pnlPct)}</td>
                    <td className="num">{r.positions}</td>
                    <td>{r.top ? <a href={href("trade", r.top.market)}>{num(r.top.size) > 0 ? "Long" : "Short"} {Math.abs(num(r.top.size))} {r.top.market}</a> : <span className="dim">flat</span>}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </div>
  );
}
