import { useAtomValue, useSetAtom } from "jotai";
import { useEffect, useMemo, useRef, useState } from "react";
import { apiKept, keptGet } from "../api/client";
import type { PlayoffGame, TeamRosterPlayer, TeamSeason, TeamStats } from "../api/types";
import { Empty, PlayerMark, StatusPill, TeamMark } from "../components/common";
import { CloseIcon } from "../components/icons";
import { advancedStatsAtom, allTeamsAtom, marketMapAtom, statsBackAtom } from "../state/atoms";
import { ordinal } from "../lib/format";
import { ValuePathChart } from "./charts";
import { SeasonValueChart, TradedChart } from "./ValueCharts";

type Tab = "value" | "seasons" | "roster" | "season";

const B = (v: number) => `$${v.toFixed(2)}B`;
const B3 = (v: number) => `$${v.toFixed(3)}B`;
const M = (v: number) => (v >= 100 ? `$${v.toFixed(0)}M` : `$${v.toFixed(1)}M`);
const signed = (v: number) => (v > 0 ? `+${v}` : v < 0 ? `−${Math.abs(v)}` : "0");
const pctSigned = (v: number) => `${v >= 0 ? "+" : "−"}${Math.abs(v * 100).toFixed(1)}%`;
const ROUND: Record<string, string> = { "Wild Card": "WC", "Divisional Round": "DIV", "Conference Championship": "CONF", "Super Bowl": "SB" };
const FINISH: Record<string, string> = { division: "Division champion", wildcard: "Wild card" };
const champion = (r: TeamSeason) => r.playoffs.some((g) => g.round.includes("Super Bowl") && g.result === "W");

/** 2010, 2016, 2017, 2018 → "2010, 2016–2018". */
function yearRuns(years: number[]): string {
  const ys = [...years].sort((a, b) => a - b);
  const out: string[] = [];
  for (let i = 0; i < ys.length; i++) {
    let j = i;
    while (j + 1 < ys.length && ys[j + 1] === ys[j] + 1) j++;
    out.push(j > i ? `${ys[i]}–${ys[j]}` : `${ys[i]}`);
    i = j;
  }
  return out.join(", ");
}

/** A player's model value by season, as a line the size of a word. */
function Spark({ values }: { values: [string, number][] }) {
  if (values.length < 2) return <span className="dim">—</span>;
  const w = 112;
  const h = 28;
  const max = Math.max(...values.map((v) => v[1]));
  const pts = values.map(([, v], i) => [2 + (i / (values.length - 1)) * (w - 4), h - 3 - (v / max) * (h - 6)] as const);
  const d = pts.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`).join("");
  const last = pts[pts.length - 1];
  return (
    <svg className="spark" width={w} height={h} viewBox={`0 0 ${w} ${h}`} role="img" aria-label={`Model value from ${M(values[0][1])} in ${values[0][0]} to ${M(values[values.length - 1][1])} in ${values[values.length - 1][0]}`}>
      <path d={d} />
      <circle cx={last[0]} cy={last[1]} r={2.5} />
    </svg>
  );
}

function Games({ games }: { games: PlayoffGame[] }) {
  return (
    <span className="po-games">
      {games.map((g, i) => (
        <span key={i} title={g.title || g.round}>
          {ROUND[g.round] ?? g.round} <b className={g.result === "W" ? "up" : "down"}>{g.result}</b> {g.score} {g.atVs === "@" ? "@" : "vs"} {g.opp}
        </span>
      ))}
    </span>
  );
}

/** A franchise's record since the 2002 realignment, from ESPN: every season with its playoff
 *  run, the titles they add up to, the form model's value season by season, the players
 *  listed here with their career peaks and awards, and this season game by game. */
export function TeamStatsView({ sym }: { sym: string }) {
  const setSym = useSetAtom(advancedStatsAtom);
  const setBack = useSetAtom(statsBackAtom);
  const markets = useAtomValue(marketMapAtom);
  const allTeams = useAtomValue(allTeamsAtom);
  const path = `/api/team/${encodeURIComponent(sym)}/stats`;
  // shown at once when this panel was open before in this tab; refreshed behind it
  const [data, setData] = useState<TeamStats | null>(() => keptGet<TeamStats>(path) ?? null);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("value");
  const closeRef = useRef<HTMLButtonElement>(null);
  const m = markets.get(sym);
  // a Spanish club: no seasons on file before this one, so no history tab and no honours
  const spain = m?.league === "spain";
  const code = m?.team || sym;
  const t = allTeams[m?.league ?? "pro"][code];

  useEffect(() => {
    let stop = false;
    apiKept<TeamStats>(path)
      .then((d) => !stop && setData(d))
      .catch((e) => !stop && !keptGet(path) && setError((e as Error).message));
    const timer = setTimeout(() => closeRef.current?.focus(), 30);
    return () => {
      stop = true;
      clearTimeout(timer);
    };
  }, [path]);

  const seasonsNewest = useMemo(() => [...(data?.seasons ?? [])].reverse(), [data]);
  const games = useMemo(() => [...(data?.thisSeason ?? [])].filter((g) => g.week !== undefined).reverse(), [data]);
  const a = data?.achievements;
  const v = (data?.model ?? {}) as Record<string, number>;
  const current = data?.seasons.find((s) => s.season === data.season);
  const openPlayer = (p: TeamRosterPlayer) => {
    setBack(sym);
    setSym(p.symbol);
  };

  const model: [string, string][] = !data
    ? []
    : spain
    ? [
        ["Fair value", typeof v.value === "number" ? B3(v.value) : "—"],
        ["Base value", B(data.base)],
        ["Form premium", typeof v.form === "number" ? pctSigned(v.form) : "—"],
        ["Record (W-D-L)", t?.record ?? "—"],
        ["Place", t?.standing?.seed ? ordinal(t.standing.seed) : "—"],
        ["Points", `${t?.points ?? 0}`],
      ]
    : data
    ? [
        ["Fair value", typeof v.value === "number" ? B3(v.value) : "—"],
        ["Forbes base", B(data.base)],
        ["Form premium", typeof v.form === "number" ? pctSigned(v.form) : "—"],
        [`${data.season} record`, current?.record ?? t?.record ?? "—"],
        ["Super Bowls", `${a?.superBowls.length ?? 0}`],
        ["Playoff trips", a ? `${a.playoffs.length} of ${a.seasons}` : "—"],
      ]
    : [];

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && setSym(null)}>
      <div className="modal stats-modal" role="dialog" aria-modal="true" aria-labelledby="stats-title">
        <div className="stats-head">
          <TeamMark abbr={code} size={48} league={m?.league} />
          <div className="stats-title">
            <h2 id="stats-title">{m?.name ?? data?.name ?? sym}</h2>
            <span className="muted">
              Advanced stats · {sym}
              {spain && t?.standing?.seed ? ` · ${ordinal(t.standing.seed)} in the table` : ""}
              {!spain && t?.standing?.conference ? ` · ${t.standing.conference}` : ""}
              {a?.since ? ` · seasons since ${a.since}` : ""}
            </span>
          </div>
          <button ref={closeRef} className="btn btn-ghost icon-btn" onClick={() => setSym(null)} aria-label="Close advanced stats">
            <CloseIcon />
          </button>
        </div>

        {model.length > 0 && (
          <dl className="stats-model" aria-label="Model and record">
            {model.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd className="num">{value}</dd>
              </div>
            ))}
          </dl>
        )}

        <div className="tabs" role="tablist">
          <button role="tab" aria-selected={tab === "value"} onClick={() => setTab("value")}>Value<span className="count">{spain ? games.length : data?.seasons.length ?? 0}</span></button>
          {!spain && <button role="tab" aria-selected={tab === "seasons"} onClick={() => setTab("seasons")}>Seasons<span className="count">{data?.seasons.length ?? 0}</span></button>}
          <button role="tab" aria-selected={tab === "roster"} onClick={() => setTab("roster")}>Players<span className="count">{data?.roster.length ?? 0}</span></button>
          <button role="tab" aria-selected={tab === "season"} onClick={() => setTab("season")}>This season<span className="count">{games.length}</span></button>
        </div>

        <div className="stats-body">
          {error && <Empty title={spain ? "Couldn't load this club's season" : "Couldn't load this franchise's history"}>{error}</Empty>}
          {!data && !error && (
            <div style={{ display: "grid", gap: 10, padding: 20 }}>
              <p className="muted" style={{ margin: 0, fontSize: 14 }}>{spain ? "Reading the season from ESPN." : "Reading every season since 2002 from ESPN. The first open takes a few seconds."}</p>
              {[0, 1, 2, 3, 4, 5].map((i) => <div key={i} className="skeleton" style={{ height: 26 }} />)}
            </div>
          )}

          {data && tab === "value" && spain && (
            <div className="value-tab">
              <section className="stats-section">
                <h3>Model value this season</h3>
                <p className="vsub muted">
                  What the club model makes of each result (points per game, goal difference and the run of form) on a base value of <b className="num">{B(data.base)}</b>. The live fair value adds the place in the table and any game in progress.
                </p>
                {data.thisSeason.length > 1 ? <ValuePathChart points={data.thisSeason} /> : <Empty title="No games played this season yet" />}
              </section>
              <section className="stats-section">
                <h3>Traded on Franchise</h3>
                <p className="vsub muted">The mark since this market listed, with the model's fair value.</p>
                <div className="vlegend" aria-hidden="true">
                  <span><i className="sw-mark" />Traded price</span>
                  <span><i className="sw-fair" />Fair value</span>
                </div>
                {data.traded ? <TradedChart mark={data.traded.mark} fair={data.traded.fair} dp={3} /> : <Empty title="No trading history yet" />}
              </section>
            </div>
          )}

          {data && tab === "value" && !spain && (
            <div className="value-tab">
              <section className="stats-section">
                <h3>Model value by season</h3>
                <p className="vsub muted">
                  What the form model makes of each season's record, point differential, closing streak and playoff seed, on today's Forbes base of{" "}
                  <b className="num">{B(data.base)}</b>. {data.season} is the market's live fair value.
                </p>
                {a && a.superBowls.length > 0 && (
                  <div className="vlegend" aria-hidden="true">
                    <span><i className="sw-ring" />Won the Super Bowl</span>
                  </div>
                )}
                {data.seasons.length > 0 ? (
                  <SeasonValueChart
                    rows={data.seasons}
                    fmt={B}
                    zero={false}
                    ring={champion}
                    tip={(r) => (
                      <>
                        <b>{r.season} · {r.record}</b>
                        <span>Model value <b className="num">{B3(r.value)}</b> · form {pctSigned(r.form)}</span>
                        <span>{r.pf} scored, {r.pa} allowed ({signed(r.diff)})</span>
                        <span>{r.run || (r.season === data.season ? "Season in progress" : "Missed the playoffs")}{FINISH[r.finish ?? ""] ? ` · ${FINISH[r.finish ?? ""].toLowerCase()}` : ""}</span>
                      </>
                    )}
                  />
                ) : (
                  <Empty title="No seasons on file" />
                )}
              </section>
              <section className="stats-section">
                <h3>Traded on Franchise</h3>
                <p className="vsub muted">The mark since this market listed, with the model's fair value.</p>
                <div className="vlegend" aria-hidden="true">
                  <span><i className="sw-mark" />Traded price</span>
                  <span><i className="sw-fair" />Fair value</span>
                </div>
                {data.traded ? <TradedChart mark={data.traded.mark} fair={data.traded.fair} dp={3} /> : <Empty title="No trading history yet" />}
              </section>
            </div>
          )}

          {data && tab === "seasons" && !spain && (
            <>
              {a && (
                <dl className="team-honours" aria-label="Titles and records">
                  <div>
                    <dt>Super Bowls</dt>
                    <dd className="num">{a.superBowls.length}</dd>
                    <small>{a.superBowls.length ? a.superBowls.map((s) => s.title || `${s.season}`).join(", ") : "None since " + a.since}</small>
                  </div>
                  <div>
                    <dt>Conference titles</dt>
                    <dd className="num">{a.conference.length}</dd>
                    <small>{a.conference.length ? yearRuns(a.conference) : "None since " + a.since}</small>
                  </div>
                  <div>
                    <dt>Division titles</dt>
                    <dd className="num">{a.divisions.length}</dd>
                    <small>{a.divisions.length ? yearRuns(a.divisions) : "None since " + a.since}</small>
                  </div>
                  <div>
                    <dt>Playoff trips</dt>
                    <dd className="num">{a.playoffs.length}<span className="dim"> of {a.seasons}</span></dd>
                    <small>{a.playoffs.length ? yearRuns(a.playoffs) : "None since " + a.since}</small>
                  </div>
                  <div>
                    <dt>Record since {a.since}</dt>
                    <dd className="num">{a.record}</dd>
                    <small>{(a.pct * 100).toFixed(1)}% · playoffs {a.playoffRecord}</small>
                  </div>
                  <div>
                    <dt>Best season</dt>
                    <dd className="num">{a.best?.record ?? "—"}</dd>
                    <small>{a.best ? `${a.best.season}, ${(a.best.pct * 100).toFixed(1)}%` : ""}</small>
                  </div>
                </dl>
              )}
              <div className="tbl-wrap">
                <table className="tbl stats-tbl team-seasons">
                  <thead>
                    <tr>
                      <th scope="col">Season</th>
                      <th scope="col" className="num">Record</th>
                      <th scope="col" className="num" title="Points scored">PF</th>
                      <th scope="col" className="num" title="Points allowed">PA</th>
                      <th scope="col" className="num" title="Point differential">Diff</th>
                      <th scope="col" title="Division champion or wild card, read from the playoff games">Finish</th>
                      <th scope="col" className="num">Home</th>
                      <th scope="col" className="num">Road</th>
                      <th scope="col" className="num" title="Record against the division">Div</th>
                      <th scope="col">Playoffs</th>
                      <th scope="col" className="num" title="The form model on today's Forbes base">Model value</th>
                    </tr>
                  </thead>
                  <tbody>
                    {seasonsNewest.map((r) => (
                      <tr key={r.season} className={champion(r) ? "is-champ" : undefined}>
                        <td className="num">{r.season}</td>
                        <td className="num">{r.record}</td>
                        <td className="num">{r.pf}</td>
                        <td className="num">{r.pa}</td>
                        <td className={`num ${r.diff > 0 ? "up" : r.diff < 0 ? "down" : ""}`}>{signed(r.diff)}</td>
                        <td>{r.finish ? <>{FINISH[r.finish]}{r.bye ? <span className="dim"> · bye</span> : ""}</> : <span className="dim">—</span>}</td>
                        <td className="num">{r.home}</td>
                        <td className="num">{r.road}</td>
                        <td className="num">{r.div}</td>
                        <td className="po-cell">
                          {r.playoffs.length ? (
                            <>
                              <span className={champion(r) ? "run-champ" : undefined}>{r.run}</span>
                              <Games games={r.playoffs} />
                            </>
                          ) : (
                            <span className="dim">{r.season === data.season ? "Season in progress" : "Missed"}</span>
                          )}
                        </td>
                        <td className="num">{B(r.value)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </>
          )}

          {data && tab === "roster" &&
            (data.roster.length === 0 ? (
              <Empty title={spain ? "No players listed for this club" : "No players listed for this franchise"} />
            ) : spain ? (
              <section className="stats-section">
                <p className="vsub muted" style={{ marginTop: 14 }}>
                  Every {m?.name ?? sym} player listed here, by today's fair value (a transfer value). Open a player for this season's match log.
                </p>
                <div className="tbl-wrap">
                  <table className="tbl stats-tbl team-roster">
                    <thead>
                      <tr>
                        <th scope="col">Player</th>
                        <th scope="col" className="num">Fair value</th>
                        <th scope="col" className="num">Mark</th>
                        <th scope="col">Status</th>
                      </tr>
                    </thead>
                    <tbody>
                      {data.roster.map((p) => (
                        <tr key={p.symbol}>
                          <td>
                            <button className="roster-name" onClick={() => openPlayer(p)}>
                              <PlayerMark name={p.name} team={code} src={p.image} size={32} league="spain" />
                              <span className="roster-who">
                                <b>{p.name}</b>
                                <small className="dim">{p.pos}{p.age ? ` · age ${p.age.toFixed(0)}` : ""}</small>
                              </span>
                            </button>
                          </td>
                          <td className="num">{M(p.value)}</td>
                          <td className="num">{M(p.mark)}</td>
                          <td>{p.status === "Active" ? <span className="dim">Active</span> : <StatusPill status={p.status} />}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </section>
            ) : (
              <section className="stats-section">
                <p className="vsub muted" style={{ marginTop: 14 }}>
                  Every {m?.name ?? sym} player listed here, by today's fair value. The line is the model's value for each career season, and the peak is the best of them. Open a player for their full stats.
                </p>
                <div className="tbl-wrap">
                  <table className="tbl stats-tbl team-roster">
                    <thead>
                      <tr>
                        <th scope="col">Player</th>
                        <th scope="col" className="num">Fair value</th>
                        <th scope="col">Value by season</th>
                        <th scope="col" className="num">Peak</th>
                        <th scope="col" className="num">Career</th>
                        <th scope="col">Awards</th>
                        <th scope="col">Status</th>
                      </tr>
                    </thead>
                    <tbody>
                      {data.roster.map((p) => (
                        <tr key={p.symbol}>
                          <td>
                            <button className="roster-name" onClick={() => openPlayer(p)}>
                              <PlayerMark name={p.name} team={sym} src={p.image} size={32} />
                              <span className="roster-who">
                                <b>{p.name}</b>
                                <small className="dim">{p.slot || p.pos} · age {p.age.toFixed(0)}</small>
                              </span>
                            </button>
                          </td>
                          <td className="num">{M(p.value)}</td>
                          <td><Spark values={p.values} /></td>
                          <td className="num">{p.peak ? <>{M(p.peak.value)}<small className="dim"> {p.peak.season}{p.peak.team && p.peak.team !== sym ? ` ${p.peak.team}` : ""}</small></> : <span className="dim">—</span>}</td>
                          <td className="num">{p.firstSeason ? <>since {p.firstSeason}<small className="dim"> · {p.seasons} seasons</small></> : <span className="dim">—</span>}</td>
                          <td className="awards">
                            {p.awards.length ? p.awards.map((w, i) => <span key={i}><b className="num">{w.season}</b> {w.name}</span>) : <span className="dim">—</span>}
                          </td>
                          <td>{p.status === "Active" ? <span className="dim">Active</span> : <StatusPill status={p.status} />}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </section>
            ))}

          {data && tab === "season" &&
            (games.length === 0 ? (
              <Empty title="No games played this season yet" />
            ) : (
              <div className="tbl-wrap">
                <table className="tbl stats-tbl">
                  <thead>
                    <tr>
                      <th scope="col">{spain ? "Rd" : "Wk"}</th>
                      <th scope="col">Opponent</th>
                      <th scope="col">Result</th>
                      <th scope="col" className="num">{spain ? "W-D-L" : "Record"}</th>
                      <th scope="col" className="num">Fair value after</th>
                      <th scope="col" className="num">Move</th>
                    </tr>
                  </thead>
                  <tbody>
                    {games.map((g, i) => {
                      const prev = games[i + 1]?.value ?? data.thisSeason[0]?.value ?? g.value;
                      const move = g.value / prev - 1;
                      return (
                        <tr key={g.ts}>
                          <td className="num">{g.week}</td>
                          <td>{g.atVs === "@" ? "@" : "vs"} {g.opp}</td>
                          <td><span className={g.result === "W" ? "up" : g.result === "L" ? "down" : "dim"}>{g.result}</span> <span className="num">{g.score}</span></td>
                          <td className="num">{g.record}</td>
                          <td className="num">{B3(g.value)}</td>
                          <td className={`num ${move > 0 ? "up" : move < 0 ? "down" : "dim"}`}>{pctSigned(move)}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                  <tfoot>
                    <tr>
                      <td colSpan={4}>{spain ? "Before the season, on the base value" : "Preseason, on the Forbes base"}</td>
                      <td className="num">{B3(data.thisSeason[0]?.value ?? data.base)}</td>
                      <td />
                    </tr>
                  </tfoot>
                </table>
              </div>
            ))}
        </div>
        <div className="stats-foot dim">
          {spain ? "This season's results from ESPN; fair values from the club model. Point at a column for its full name." : "Seasons, playoffs and awards from ESPN; past seasons are kept for 12 hours, the current one for 10 minutes. Point at a column for its full name."}
        </div>
      </div>
    </div>
  );
}
