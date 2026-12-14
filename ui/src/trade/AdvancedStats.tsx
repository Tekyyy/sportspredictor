import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { useEffect, useMemo, useRef, useState } from "react";
import { apiKept, keptGet } from "../api/client";
import type { PlayerStats } from "../api/types";
import { Empty, PlayerMark } from "../components/common";
import { CloseIcon } from "../components/icons";
import { advancedStatsAtom, marketMapAtom, statsBackAtom } from "../state/atoms";
import { TeamStatsView } from "./TeamStats";
import { SeasonValueChart, TradedChart } from "./ValueCharts";

type Tab = "value" | "season" | "career" | "splits";

const MODEL_ROWS: [string, string, (v: number) => string][] = [
  ["value", "Fair value", (v) => `$${v.toFixed(1)}M`],
  ["apy", "Market salary (APY)", (v) => `$${v.toFixed(1)}M`],
  ["ppgSeason", "Fantasy pts/game · season", (v) => v.toFixed(1)],
  ["ppgLast5", "Fantasy pts/game · last 5", (v) => v.toFixed(1)],
  ["ppgBlend", "Blended pts/game", (v) => v.toFixed(1)],
  ["z", "Production score (z)", (v) => v.toFixed(2)],
  ["age", "Age", (v) => v.toFixed(0)],
  ["effYears", "Discounted prime years", (v) => v.toFixed(2)],
  ["availability", "Availability", (v) => `×${v.toFixed(2)}`],
];

/** A college player's model: an endorsement (NIL) value from production, no contract and no age curve. */
const COLLEGE_MODEL_ROWS: [string, string, (v: number) => string][] = [
  ["value", "Fair value", (v) => `$${v.toFixed(2)}M`],
  ["apy", "Endorsement value (a year)", (v) => `$${v.toFixed(2)}M`],
  ["ppgSeason", "Fantasy pts/game · season", (v) => v.toFixed(1)],
  ["ppgLast5", "Fantasy pts/game · last 5", (v) => v.toFixed(1)],
  ["ppgBlend", "Blended pts/game", (v) => v.toFixed(1)],
  ["z", "Production score", (v) => v.toFixed(2)],
  ["availability", "Availability", (v) => `×${v.toFixed(2)}`],
];

/** A Spanish player's model: a transfer value from output, club size, starts, age and fitness. */
const SOCCER_MODEL_ROWS: [string, string, (v: number) => string][] = [
  ["value", "Fair value (transfer)", (v) => `$${v.toFixed(1)}M`],
  ["base", "Output value at a $1B club", (v) => `$${v.toFixed(1)}M`],
  ["perGame", "Output a game", (v) => v.toFixed(2)],
  ["z", "Production score", (v) => v.toFixed(2)],
  ["clubScale", "Club size", (v) => `×${v.toFixed(2)}`],
  ["startsShare", "Share of starts", (v) => `${(v * 100).toFixed(0)}%`],
  ["ageFactor", "Age", (v) => `×${v.toFixed(2)}`],
  ["availability", "Availability", (v) => `×${v.toFixed(2)}`],
];

/** ESPN calls its home/away group just "split". */
const splitTitle = (t: string) => (t.toLowerCase() === "split" ? "Home / Away" : t);

function gameDate(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString([], { month: "short", day: "numeric" });
}

/** A stat column header: the short label, its full name on hover. */
function Th({ label, title }: { label: string; title?: string }) {
  return (
    <th className="num" title={title || label} scope="col">
      {label}
    </th>
  );
}

/** The advanced stats panel: a franchise's history or a player's stats, whichever market
 *  is open. It owns what both share: Escape closes it, and focus goes back to the button
 *  that opened it, however many players and teams were opened in between. */
export function AdvancedStats() {
  const [sym, setSym] = useAtom(advancedStatsAtom);
  const setBack = useSetAtom(statsBackAtom);
  const markets = useAtomValue(marketMapAtom);
  const open = sym !== null;
  const opener = useRef<Element | null>(null);
  useEffect(() => {
    if (!open) return;
    opener.current = document.activeElement;
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setSym(null);
    // going to another page (the back button, a link) closes it too
    const away = () => setSym(null);
    document.addEventListener("keydown", esc);
    window.addEventListener("hashchange", away);
    return () => {
      document.removeEventListener("keydown", esc);
      window.removeEventListener("hashchange", away);
      setBack(null);
      (opener.current as HTMLElement | null)?.focus?.();
    };
  }, [open, setSym, setBack]);
  if (!sym) return null;
  return markets.get(sym)?.kind === "team" ? <TeamStatsView key={sym} sym={sym} /> : <PlayerStatsView key={sym} sym={sym} />;
}

/** "Back to Kansas City Chiefs", when a player was opened from a franchise's roster. */
export function StatsBack() {
  const [back, setBack] = useAtom(statsBackAtom);
  const setSym = useSetAtom(advancedStatsAtom);
  const markets = useAtomValue(marketMapAtom);
  if (!back) return null;
  return (
    <button
      className="btn btn-sm btn-ghost stats-back"
      onClick={() => {
        setBack(null);
        setSym(back);
      }}
    >
      ← {markets.get(back)?.name ?? back}
    </button>
  );
}

/** Every stat ESPN keeps for one player: this season game by game, the career by season
 *  and category, and the splits, with the model's own inputs on top. Opened from the
 *  Advanced stats button on a player's market, or from a franchise's roster. */
function PlayerStatsView({ sym }: { sym: string }) {
  const setSym = useSetAtom(advancedStatsAtom);
  const markets = useAtomValue(marketMapAtom);
  const path = `/api/player/${encodeURIComponent(sym)}/stats`;
  // shown at once when this panel was open before in this tab; refreshed behind it
  const [data, setData] = useState<PlayerStats | null>(() => keptGet<PlayerStats>(path) ?? null);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>("value");
  const [split, setSplit] = useState(0);
  const closeRef = useRef<HTMLButtonElement>(null);
  const m = markets.get(sym);
  const college = m?.league === "college";
  const spain = m?.league === "spain";

  useEffect(() => {
    let stop = false;
    apiKept<PlayerStats>(path)
      .then((d) => !stop && setData(d))
      .catch((e) => !stop && !keptGet(path) && setError((e as Error).message));
    const t = setTimeout(() => closeRef.current?.focus(), 30);
    return () => {
      stop = true;
      clearTimeout(t);
    };
  }, [path]);

  const model = useMemo(() => {
    const v = data?.model ?? {};
    return (college ? COLLEGE_MODEL_ROWS : spain ? SOCCER_MODEL_ROWS : MODEL_ROWS).filter(([k]) => typeof (v as Record<string, unknown>)[k] === "number").map(([k, label, f]) => [label, f((v as Record<string, number>)[k])] as const);
  }, [data, college, spain]);

  const log = data?.gameLog;
  const career = data?.career ?? [];
  const splits = data?.splits;
  const group = splits?.groups[Math.min(split, (splits?.groups.length ?? 1) - 1)];

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && setSym(null)}>
      <div className="modal stats-modal" role="dialog" aria-modal="true" aria-labelledby="stats-title">
        <StatsBack />
        <div className="stats-head">
          {m && <PlayerMark name={m.name} team={m.team} src={m.image} size={48} league={m.league} />}
          <div className="stats-title">
            <h2 id="stats-title">{m?.name ?? data?.name ?? sym}</h2>
            <span className="muted">
              Advanced stats · {m?.pos ?? data?.pos} · {m?.team ?? data?.team}
              {log?.season ? ` · ${log.season}` : ""}
            </span>
          </div>
          <button ref={closeRef} className="btn btn-ghost icon-btn" onClick={() => setSym(null)} aria-label="Close advanced stats">
            <CloseIcon />
          </button>
        </div>

        {model.length > 0 && (
          <dl className="stats-model" aria-label="Model inputs">
            {model.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd className="num">{value}</dd>
              </div>
            ))}
          </dl>
        )}

        <div className="tabs" role="tablist">
          <button role="tab" aria-selected={tab === "value"} onClick={() => setTab("value")}>Value<span className="count">{data?.history?.length ?? 0}</span></button>
          <button role="tab" aria-selected={tab === "season"} onClick={() => setTab("season")}>This season<span className="count">{log?.games.length ?? 0}</span></button>
          <button role="tab" aria-selected={tab === "career"} onClick={() => setTab("career")}>Career<span className="count">{career.length}</span></button>
          <button role="tab" aria-selected={tab === "splits"} onClick={() => setTab("splits")}>Splits<span className="count">{splits?.groups.length ?? 0}</span></button>
        </div>

        <div className="stats-body">
          {error && <Empty title="Couldn't load this player's stats">{error}</Empty>}
          {!data && !error && (
            <div style={{ display: "grid", gap: 10, padding: 20 }}>
              {[0, 1, 2, 3, 4, 5].map((i) => <div key={i} className="skeleton" style={{ height: 26 }} />)}
            </div>
          )}

          {data && tab === "value" && (
            <div className="value-tab">
              {!college && !spain && (
              <section className="stats-section">
                <h3>Model value by season</h3>
                <p className="vsub muted">
                  What the pricing model makes of each season's production, at the age he was that year and fully healthy.
                  {typeof data.model?.value === "number" && (
                    <>
                      {" "}Today it values him at <b className="num">${(data.model.value as number).toFixed(1)}M</b>.
                    </>
                  )}
                </p>
                {data.history && data.history.length > 0 ? <SeasonValueChart rows={data.history} /> : <Empty title="No career seasons on file" />}
              </section>
              )}
              <section className="stats-section">
                <h3>Traded on Franchise</h3>
                <p className="vsub muted">The mark since this market listed, with the model's fair value.</p>
                <div className="vlegend" aria-hidden="true">
                  <span><i className="sw-mark" />Traded price</span>
                  <span><i className="sw-fair" />Fair value</span>
                </div>
                {data.traded ? <TradedChart mark={data.traded.mark} fair={data.traded.fair} dp={2} /> : <Empty title="No trading history yet" />}
              </section>
            </div>
          )}

          {data && tab === "season" &&
            (!log || log.games.length === 0 ? (
              <Empty title="No games this season yet" />
            ) : (
              <div className="tbl-wrap">
                <table className="tbl stats-tbl">
                  <thead>
                    <tr className="stats-groups">
                      <th colSpan={3} />
                      {log.groups.map((g, i) => <th key={i} colSpan={g.span}>{g.title}</th>)}
                    </tr>
                    <tr>
                      <th scope="col">{spain ? "Date" : "Wk"}</th>
                      <th scope="col">Opponent</th>
                      <th scope="col">Result</th>
                      {log.labels.map((l, i) => <Th key={i} label={l} title={log.descriptions[i]} />)}
                    </tr>
                  </thead>
                  <tbody>
                    {log.games.map((g) => (
                      <tr key={g.id}>
                        <td className="num">{g.week ?? ""}<span className="dim"> {gameDate(g.date)}</span></td>
                        <td>{g.atVs} {g.opp}</td>
                        <td><span className={g.result === "W" ? "up" : g.result === "L" ? "down" : "dim"}>{g.result}</span> <span className="num">{g.score}</span></td>
                        {g.stats.map((v, i) => <td key={i} className="num">{v}</td>)}
                      </tr>
                    ))}
                  </tbody>
                  {log.totals.length > 0 && (
                    <tfoot>
                      <tr>
                        <td colSpan={3}>Season</td>
                        {log.totals.map((v, i) => <td key={i} className="num">{v}</td>)}
                      </tr>
                    </tfoot>
                  )}
                </table>
              </div>
            ))}

          {data && tab === "career" &&
            (career.length === 0 ? (
              <Empty title="No career stats on file" />
            ) : (
              career.map((c) => (
                <section key={c.name} className="stats-section">
                  <h3>{c.title}</h3>
                  <div className="tbl-wrap">
                    <table className="tbl stats-tbl">
                      <thead>
                        <tr>
                          <th scope="col">Season</th>
                          <th scope="col">Team</th>
                          {c.labels.map((l, i) => <Th key={i} label={l} title={c.descriptions[i]} />)}
                        </tr>
                      </thead>
                      <tbody>
                        {[...c.rows].reverse().map((r, i) => (
                          <tr key={i}>
                            <td className="num">{r.season}</td>
                            <td>{r.team}</td>
                            {r.stats.map((v, j) => <td key={j} className="num">{v}</td>)}
                          </tr>
                        ))}
                      </tbody>
                      {c.totals.length > 0 && (
                        <tfoot>
                          <tr>
                            <td colSpan={2}>Career</td>
                            {c.totals.map((v, i) => <td key={i} className="num">{v}</td>)}
                          </tr>
                        </tfoot>
                      )}
                    </table>
                  </div>
                </section>
              ))
            ))}

          {data && tab === "splits" &&
            (!splits || splits.groups.length === 0 || !group ? (
              <Empty title="No splits on file" />
            ) : (
              <>
                <div className="stats-chips" role="group" aria-label="Split">
                  {splits.groups.map((g, i) => (
                    <button key={g.name} className={`btn btn-sm${i === split ? " is-on" : ""}`} aria-pressed={i === split} onClick={() => setSplit(i)}>
                      {splitTitle(g.title)}
                    </button>
                  ))}
                </div>
                <div className="tbl-wrap">
                  <table className="tbl stats-tbl">
                    <thead>
                      <tr>
                        <th scope="col">{splitTitle(group.title)}</th>
                        {splits.labels.map((l, i) => <Th key={i} label={l} title={splits.descriptions[i]} />)}
                      </tr>
                    </thead>
                    <tbody>
                      {group.rows.map((r) => (
                        <tr key={r.name}>
                          <td>{r.name}</td>
                          {r.stats.map((v, j) => <td key={j} className="num">{v}</td>)}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </>
            ))}
        </div>
        <div className="stats-foot dim">Stats from ESPN, refreshed every 10 minutes. Point at a column for its full name.</div>
      </div>
    </div>
  );
}
