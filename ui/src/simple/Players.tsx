import { useAtomValue } from "jotai";
import { useEffect, useMemo, useState } from "react";
import { TeamOptionMark } from "../components/common";
import { Dropdown } from "../components/Dropdown";
import { SearchIcon } from "../components/icons";
import { leagueAtom, marketsAtom } from "../state/atoms";
import { MarketCard, MarketCardSkeleton, useTeamsOf } from "./parts";
import { simpleHref, simpleQuery } from "./route";
import { filterPlayers, marketsOf } from "./search";

const PRO_POSITIONS = ["ALL", "QB", "RB", "WR", "TE", "EDGE", "DL", "LB", "CB", "S"];
/** college lists quarterbacks, running backs and receivers only */
const COLLEGE_POSITIONS = ["ALL", "QB", "RB", "WR", "TE"];
/** soccer: forwards, midfielders, defenders and goalkeepers */
const SOCCER_POSITIONS = ["ALL", "FWD", "MID", "DEF", "GK"];
const SOCCER_POSITION_NAME: Record<string, string> = { FWD: "Forwards", MID: "Midfielders", DEF: "Defenders", GK: "Goalkeepers" };
const CONFERENCES = ["ALL", "SEC", "Big Ten", "Big 12", "ACC", "Notre Dame"];
const PAGE = 48;

export function Players() {
  const all = useAtomValue(marketsAtom);
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const teams = useTeamsOf(league);
  const markets = useMemo(() => marketsOf(all, league), [all, league]);
  const POSITIONS = college ? COLLEGE_POSITIONS : spain ? SOCCER_POSITIONS : PRO_POSITIONS;
  const teamWord = college ? "school" : spain ? "club" : "team";
  // the filters start from the address (Back, or "Show players" from Franchises) and are written back to it
  const [initial] = useState(() => simpleQuery(location.hash));
  const [query, setQuery] = useState(initial.q ?? "");
  const [pos, setPos] = useState(POSITIONS.includes(initial.pos ?? "") ? initial.pos : "ALL");
  const [team, setTeam] = useState(initial.team ?? "ALL");
  const [hurt, setHurt] = useState(initial.hurt === "1");
  const [conf, setConf] = useState(college && CONFERENCES.includes(initial.conf ?? "") ? initial.conf : "ALL");
  const [shown, setShown] = useState(PAGE);

  useEffect(() => {
    const next = simpleHref("players", null, { q: query.trim(), pos: pos === "ALL" ? "" : pos, team: team === "ALL" ? "" : team, conf: conf === "ALL" ? "" : conf, hurt: hurt ? "1" : "" });
    if (location.hash !== next) history.replaceState(null, "", next);
  }, [query, pos, team, conf, hurt]);

  // college: a school's conference, for the conference filter and the school list
  const confOf = useMemo(() => Object.fromEntries(Object.values(teams).map((t) => [t.team.abbr, t.conference ?? t.standing?.conference ?? ""])), [teams]);

  const teamOptions = useMemo(
    () => Object.values(teams).filter((t) => conf === "ALL" || confOf[t.team.abbr] === conf).map((t) => t.team).sort((a, b) => a.name.localeCompare(b.name)),
    [teams, conf, confOf],
  );
  const { list, other } = useMemo(() => {
    const words = (abbr: string) => {
      const t = teams[abbr]?.team;
      return t ? [t.name, t.short, t.location] : [];
    };
    return filterPlayers(markets, words, { q: query, pos, team, hurt, conf }, confOf);
  }, [markets, teams, query, pos, team, hurt, conf, confOf]);

  const reset = () => setShown(PAGE);
  const clear = () => {
    setQuery("");
    setPos("ALL");
    setTeam("ALL");
    setHurt(false);
    setConf("ALL");
    reset();
  };
  const filtered = query.trim() !== "" || pos !== "ALL" || team !== "ALL" || conf !== "ALL" || hurt;

  return (
    <div className="s-page">
      <h1 className="s-h1">Players</h1>
      <p className="s-lede">
        {college
          ? "Every starting quarterback, running back and receiver at the 68 biggest college programs. Prices move with their stats after every game."
          : spain
            ? "Each La Liga club's usual starting eleven. Prices are transfer values that move with goals, assists, the club's defence and how often they start."
            : "Every starting player you can trade. Prices move with their stats after every game."}
      </p>

      <div className="s-filters">
        <label className="s-search">
          <SearchIcon className="icon s-search__icon" />
          <span className="s-sr">Search players</span>
          <input
            type="search"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              reset();
            }}
            placeholder={`Search a player or a ${teamWord}`}
            autoComplete="off"
          />
        </label>
        {college && (
          <Dropdown
            label="Conference"
            value={conf}
            options={CONFERENCES.map((c) => (c === "ALL" ? { value: c, label: "All conferences", sep: true } : { value: c, label: c }))}
            onChange={(v) => {
              setConf(v);
              // a school outside the new conference no longer applies
              if (v !== "ALL" && team !== "ALL" && confOf[team] !== v) setTeam("ALL");
              reset();
            }}
          />
        )}
        <Dropdown
          label={college ? "School" : spain ? "Club" : "Team"}
          value={team}
          options={[
            { value: "ALL", label: college ? "All schools" : spain ? "All clubs" : "All teams", sep: true },
            ...teamOptions.map((t) => ({ value: t.abbr, label: t.name, mark: <TeamOptionMark abbr={t.abbr} league={league} /> })),
          ]}
          onChange={(v) => {
            setTeam(v);
            reset();
          }}
        />
        <button
          type="button"
          className="s-toggle"
          aria-pressed={hurt}
          onClick={() => {
            setHurt((v) => !v);
            reset();
          }}
        >
          <span className="s-switch__track" aria-hidden="true">
            <i />
          </span>
          Injured only
        </button>
      </div>
      <div className="s-chips" role="group" aria-label="Position">
        {POSITIONS.map((p) => (
          <button
            key={p}
            type="button"
            aria-pressed={pos === p}
            onClick={() => {
              setPos(p);
              reset();
            }}
          >
            {p === "ALL" ? "All positions" : spain ? SOCCER_POSITION_NAME[p] ?? p : p}
          </button>
        ))}
      </div>

      {markets.length === 0 ? (
        <div className="s-grid">
          {Array.from({ length: 9 }, (_, i) => (
            <MarketCardSkeleton key={i} />
          ))}
        </div>
      ) : list.length === 0 ? (
        <div className="s-empty s-card">
          {other > 0 && pos === "ALL" && team === "ALL" && !hurt ? (
            <>
              <h3>No players match “{query.trim()}”</h3>
              <p>{other === 1 ? `1 ${teamWord} does.` : `${other} ${teamWord}s do.`}</p>
              <a className="s-btn s-btn--primary" href={simpleHref("franchises", null, { q: query.trim() })}>
                {spain ? "Show clubs" : "Show franchises"}
              </a>
            </>
          ) : (
            <>
              <h3>No players match those filters</h3>
              <p>Try another position or {teamWord}, or a player's last name.</p>
              <button type="button" className="s-btn s-btn--tonal" onClick={clear}>
                Clear filters
              </button>
            </>
          )}
        </div>
      ) : (
        <>
          <p className="s-count s-muted">
            {list.length === 1 ? "1 player" : `${list.length} players`}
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
            {list.slice(0, shown).map((m) => (
              <MarketCard key={m.symbol} m={m} />
            ))}
          </div>
          {list.length > shown && (
            <div className="s-more">
              <button type="button" className="s-btn s-btn--tonal" onClick={() => setShown((n) => n + PAGE)}>
                Show {Math.min(PAGE, list.length - shown)} more
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}
