import { useAtomValue } from "jotai";
import { useEffect, useMemo, useState } from "react";
import { DIVISIONS } from "../components/common";
import { Dropdown } from "../components/Dropdown";
import { SearchIcon } from "../components/icons";
import { leagueAtom, marketsAtom, spainTeamsAtom, teamsAtom } from "../state/atoms";
import { MarketCard, MarketCardSkeleton } from "./parts";
import { simpleHref, simpleQuery } from "./route";
import { filterTeams, marketsOf, searchMarkets, type TeamFilters } from "./search";

const CONFERENCES: TeamFilters["conf"][] = ["ALL", "AFC", "NFC"];

type ClubSort = "value" | "table";

/** La Liga's version of the page: the twenty clubs, by value or by place in the table. */
function Clubs() {
  const all = useAtomValue(marketsAtom);
  const clubs = useAtomValue(spainTeamsAtom);
  const [initial] = useState(() => simpleQuery(location.hash));
  const [query, setQuery] = useState(initial.q ?? "");
  const [sort, setSort] = useState<ClubSort>(initial.sort === "table" ? "table" : "value");

  useEffect(() => {
    const next = simpleHref("franchises", null, { q: query.trim(), sort: sort === "value" ? "" : sort });
    if (location.hash !== next) history.replaceState(null, "", next);
  }, [query, sort]);

  const markets = useMemo(() => marketsOf(all, "spain"), [all]);
  const { list, other } = useMemo(() => {
    const words = (abbr: string) => {
      const t = clubs[abbr]?.team;
      return t ? [t.name, t.short, t.location] : [];
    };
    const found = searchMarkets(markets, words, "team", query);
    const place = (abbr: string) => clubs[abbr]?.standing?.seed ?? 99;
    return { list: sort === "table" ? [...found.list].sort((a, b) => place(a.team) - place(b.team)) : found.list, other: found.other };
  }, [markets, clubs, query, sort]);

  return (
    <div className="s-page">
      <h1 className="s-h1">Clubs</h1>
      <p className="s-lede">All {Object.keys(clubs).length || 20} La Liga clubs. Each price is the whole club's value, and it moves with every result.</p>

      <div className="s-filters">
        <label className="s-search">
          <SearchIcon className="icon s-search__icon" />
          <span className="s-sr">Search clubs</span>
          <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search a club or a city" autoComplete="off" />
        </label>
      </div>
      <div className="s-chips" role="group" aria-label="Order">
        <button type="button" aria-pressed={sort === "value"} onClick={() => setSort("value")}>
          Most valuable
        </button>
        <button type="button" aria-pressed={sort === "table"} onClick={() => setSort("table")}>
          League table
        </button>
      </div>

      {markets.length === 0 ? (
        <div className="s-grid">
          {Array.from({ length: 8 }, (_, i) => (
            <MarketCardSkeleton key={i} />
          ))}
        </div>
      ) : list.length === 0 ? (
        <div className="s-empty s-card">
          <h3>No clubs match “{query.trim()}”</h3>
          {other > 0 ? (
            <>
              <p>{other === 1 ? "1 player does." : `${other} players do.`}</p>
              <a className="s-btn s-btn--primary" href={simpleHref("players", null, { q: query.trim() })}>
                Show players
              </a>
            </>
          ) : (
            <>
              <p>Try a club's name or its city.</p>
              <button type="button" className="s-btn s-btn--tonal" onClick={() => setQuery("")}>
                Clear the search
              </button>
            </>
          )}
        </div>
      ) : (
        <>
          <p className="s-count s-muted">{list.length === 1 ? "1 club" : `${list.length} clubs`}</p>
          <div className="s-grid">
            {list.map((m) => (
              <MarketCard key={m.symbol} m={m} />
            ))}
          </div>
        </>
      )}
    </div>
  );
}

export function Franchises() {
  return useAtomValue(leagueAtom) === "spain" ? <Clubs /> : <ProFranchises />;
}

function ProFranchises() {
  const all = useAtomValue(marketsAtom);
  // pro franchises only: Spanish clubs are team markets too
  const markets = useMemo(() => marketsOf(all, "pro"), [all]);
  const teams = useAtomValue(teamsAtom);
  // the filters start from the address (Back, or "Show franchises" from Players) and are written back to it
  const [initial] = useState(() => simpleQuery(location.hash));
  const [query, setQuery] = useState(initial.q ?? "");
  const [conf, setConf] = useState<TeamFilters["conf"]>(initial.conf === "AFC" || initial.conf === "NFC" ? initial.conf : "ALL");
  const [division, setDivision] = useState(DIVISIONS.some((d) => d.name === initial.division) ? initial.division : "ALL");

  useEffect(() => {
    const next = simpleHref("franchises", null, { q: query.trim(), conf: conf === "ALL" ? "" : conf, division: division === "ALL" ? "" : division });
    if (location.hash !== next) history.replaceState(null, "", next);
  }, [query, conf, division]);

  const divisions = DIVISIONS.filter((d) => conf === "ALL" || d.name.startsWith(conf));
  const { list, other } = useMemo(() => {
    const words = (abbr: string) => {
      const t = teams[abbr]?.team;
      return t ? [t.name, t.short, t.location] : [];
    };
    return filterTeams(markets, words, { q: query, conf, division }, DIVISIONS);
  }, [markets, teams, query, conf, division]);

  const clear = () => {
    setQuery("");
    setConf("ALL");
    setDivision("ALL");
  };
  const filtered = query.trim() !== "" || conf !== "ALL" || division !== "ALL";

  return (
    <div className="s-page">
      <h1 className="s-h1">Franchises</h1>
      <p className="s-lede">All 32 teams you can trade. Each price is the whole team's value, and it moves with every result.</p>

      <div className="s-filters">
        <label className="s-search">
          <SearchIcon className="icon s-search__icon" />
          <span className="s-sr">Search teams</span>
          <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search a team or a city" autoComplete="off" />
        </label>
        <Dropdown
          label="Division"
          value={division}
          options={[{ value: "ALL", label: "All divisions", sep: true }, ...divisions.map((d) => ({ value: d.name, label: d.name }))]}
          onChange={setDivision}
        />
      </div>
      <div className="s-chips" role="group" aria-label="Conference">
        {CONFERENCES.map((c) => (
          <button
            key={c}
            type="button"
            aria-pressed={conf === c}
            onClick={() => {
              setConf(c);
              if (c !== "ALL" && !division.startsWith(c)) setDivision("ALL");
            }}
          >
            {c === "ALL" ? "Both conferences" : c}
          </button>
        ))}
      </div>

      {markets.length === 0 ? (
        <div className="s-grid">
          {Array.from({ length: 8 }, (_, i) => (
            <MarketCardSkeleton key={i} />
          ))}
        </div>
      ) : list.length === 0 ? (
        <div className="s-empty s-card">
          {other > 0 && conf === "ALL" && division === "ALL" ? (
            <>
              <h3>No teams match “{query.trim()}”</h3>
              <p>{other === 1 ? "1 player does." : `${other} players do.`}</p>
              <a className="s-btn s-btn--primary" href={simpleHref("players", null, { q: query.trim() })}>
                Show players
              </a>
            </>
          ) : (
            <>
              <h3>No teams match those filters</h3>
              <p>Try a team's city or nickname, or another division.</p>
              <button type="button" className="s-btn s-btn--tonal" onClick={clear}>
                Clear filters
              </button>
            </>
          )}
        </div>
      ) : (
        <>
          <p className="s-count s-muted">
            {list.length === 1 ? "1 team" : `${list.length} teams`}
            {filtered && (
              <>
                {" · "}
                <button type="button" className="s-textbtn" onClick={clear}>
                  Clear filters
                </button>
              </>
            )}
          </p>
          <div className="s-grid">
            {list.map((m) => (
              <MarketCard key={m.symbol} m={m} />
            ))}
          </div>
        </>
      )}
    </div>
  );
}
