import { useAtomValue, useSetAtom } from "jotai";
import {
  AreaSeries,
  ColorType,
  CrosshairMode,
  LineSeries,
  LineStyle,
  LineType,
  createChart,
  type IChartApi,
  type ISeriesApi,
  type UTCTimestamp,
} from "lightweight-charts";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { api } from "../api/client";
import type { Game, MarketDetail, MarketSummary, PlayerValuation, SoccerValuation, TeamValuation } from "../api/types";
import { PlayerMark, StatusPill } from "../components/common";
import { compactUsd, countdown, intervalLabel, kickoff, ordinal, pct, price, rate, tone, unit } from "../lib/format";
import { advancedStatsAtom, href, themeAtom } from "../state/atoms";
import { GameLogBars } from "./charts";

/** The chart's ranges: the server keeps a day of minute candles and a month of hours. */
const RANGES = [
  { label: "1H", tf: 60, limit: 60, span: "the last hour" },
  { label: "1D", tf: 900, limit: 96, span: "the last day" },
  { label: "1W", tf: 3600, limit: 168, span: "the last week" },
  { label: "1M", tf: 14400, limit: 180, span: "the last month" },
] as const;

type Row = [number, number, number, number, number, number, number];

function cssVar(name: string) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** "$16.812B" / "$151.20M": a price at the precision the tables show it. */
const money = (m: MarketSummary, v: number) => `$${price(v, m.kind === "team" ? 3 : 2)}${unit(m)}`;

function alpha(hex: string, a: number) {
  const m = /^#([0-9a-f]{6})$/i.exec(hex);
  if (!m) return hex;
  const n = parseInt(m[1], 16);
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
}

/** The mark over a chosen range, with the model's fair value as a dashed step line. One
 *  unit, one axis. The page scrolls through it: the chart never takes the wheel. */
function PeekChart({ m, anchorHistory }: { m: MarketSummary; anchorHistory: [number, number][] }) {
  const host = useRef<HTMLDivElement>(null);
  const chart = useRef<IChartApi | null>(null);
  const markS = useRef<ISeriesApi<"Area"> | null>(null);
  const fairS = useRef<ISeriesApi<"Line"> | null>(null);
  const [range, setRange] = useState(1);
  const [rows, setRows] = useState<Row[] | null>(null);
  const [hover, setHover] = useState<{ t: number; mark: number; fair?: number } | null>(null);
  const theme = useAtomValue(themeAtom);
  const dp = m.kind === "team" ? 3 : 2;
  const r = RANGES[range];

  useEffect(() => {
    if (!host.current) return;
    const text = cssVar("--text-3");
    const grid = cssVar("--border");
    const c = createChart(host.current, {
      autoSize: true,
      layout: { background: { type: ColorType.Solid, color: "transparent" }, textColor: text, fontFamily: cssVar("--font-num"), fontSize: 12, attributionLogo: false },
      grid: { vertLines: { visible: false }, horzLines: { color: grid } },
      rightPriceScale: { borderVisible: false, scaleMargins: { top: 0.12, bottom: 0.08 } },
      timeScale: { borderVisible: false, timeVisible: true, secondsVisible: false, fixLeftEdge: true, fixRightEdge: true },
      crosshair: { mode: CrosshairMode.Magnet, vertLine: { labelVisible: false }, horzLine: { labelVisible: false } },
      handleScroll: false,
      handleScale: false,
      localization: { priceFormatter: (p: number) => price(p, dp) },
    });
    markS.current = c.addSeries(AreaSeries, {
      lineWidth: 2,
      priceLineVisible: false,
      lastValueVisible: true,
      crosshairMarkerRadius: 4,
      priceFormat: { type: "price", precision: dp, minMove: 1 / 10 ** dp },
    });
    fairS.current = c.addSeries(LineSeries, {
      color: cssVar("--series-2"),
      lineWidth: 2,
      lineStyle: LineStyle.Dashed,
      lineType: LineType.WithSteps,
      priceLineVisible: false,
      lastValueVisible: false,
      crosshairMarkerVisible: false,
    });
    c.subscribeCrosshairMove((p) => {
      const a = p.seriesData.get(markS.current!) as { value: number } | undefined;
      const f = p.seriesData.get(fairS.current!) as { value: number } | undefined;
      if (!a || p.time === undefined) return setHover(null);
      setHover({ t: p.time as number, mark: a.value, fair: f?.value });
    });
    chart.current = c;
    return () => {
      c.remove();
      chart.current = null;
      markS.current = null;
      fairS.current = null;
    };
  }, [theme, dp]);

  useEffect(() => {
    let stop = false;
    const load = () =>
      api<{ candles: Row[] }>(`/api/candles?market=${encodeURIComponent(m.symbol)}&tf=${r.tf}&limit=${r.limit}`)
        .then((x) => !stop && setRows(x.candles))
        .catch(() => !stop && setRows((prev) => prev ?? []));
    load();
    const id = window.setInterval(load, r.tf <= 900 ? 30_000 : 120_000);
    return () => {
      stop = true;
      window.clearInterval(id);
    };
  }, [m.symbol, r.tf, r.limit]);

  const first = rows && rows.length ? rows[0][1] : null;
  const move = first ? m.mark / first - 1 : 0;
  const t = tone(parseFloat((move * 100).toFixed(2)));

  // draw: the area takes the range's direction, the fair value runs across the same span
  useEffect(() => {
    const a = markS.current;
    const f = fairS.current;
    if (!a || !f || !rows) return;
    const line = cssVar(t === "up" ? "--up" : t === "down" ? "--down" : "--text-3");
    a.applyOptions({ lineColor: line, topColor: alpha(line, 0.22), bottomColor: alpha(line, 0) });
    const now = Math.floor(Date.now() / 1000);
    const bucket = now - (now % r.tf);
    const pts = rows.map((x) => ({ time: x[0] as UTCTimestamp, value: x[4] }));
    if (!pts.length || pts[pts.length - 1].time < bucket) pts.push({ time: bucket as UTCTimestamp, value: m.mark });
    else pts[pts.length - 1] = { time: pts[pts.length - 1].time, value: m.mark };
    a.setData(pts);
    const from = pts[0].time as number;
    const fair = new Map<number, number>();
    const before = anchorHistory.filter(([ts]) => ts < from).pop();
    fair.set(from, before ? before[1] : anchorHistory.length ? anchorHistory[0][1] : m.anchor);
    for (const [ts, v] of anchorHistory) if (ts >= from) fair.set(ts - (ts % r.tf), v);
    fair.set(bucket, m.anchor);
    f.setData([...fair.entries()].sort((x, y) => x[0] - y[0]).map(([time, value]) => ({ time: time as UTCTimestamp, value })));
    chart.current?.timeScale().fitContent();
  }, [rows, anchorHistory, m.mark, m.anchor, t, r.tf, theme]);

  const when = (ts: number) =>
    new Date(ts * 1000).toLocaleString([], r.tf >= 3600 ? { month: "short", day: "numeric", hour: "numeric" } : { weekday: "short", hour: "numeric", minute: "2-digit" });

  return (
    <div className="peek-chart">
      <div className="peek-chart-h">
        <div className="seg" role="group" aria-label="Chart range">
          {RANGES.map((x, i) => (
            <button key={x.label} aria-pressed={range === i} onClick={() => setRange(i)}>
              {x.label}
            </button>
          ))}
        </div>
        <span className="peek-readout num">
          {hover ? (
            <>
              <span className="dim">{when(hover.t)}</span> <b>{money(m, hover.mark)}</b>
              {hover.fair !== undefined && <span className="dim"> · fair value {money(m, hover.fair)}</span>}
            </>
          ) : first ? (
            <>
              <b className={t}>{pct(move)}</b> <span className="dim">over {r.span}</span>
            </>
          ) : null}
        </span>
      </div>
      <div className="peek-plot">
        <div ref={host} style={{ position: "absolute", inset: 0 }} />
        {rows && rows.length < 2 && <div className="peek-plot-empty">The price history fills in as the market trades. Try 1H.</div>}
      </div>
      <div className="peek-legend">
        <span><i className="lg-swatch" style={{ background: t === "up" ? "var(--up)" : t === "down" ? "var(--down)" : "var(--text-3)" }} />Mark</span>
        <span><i className="lg-swatch dashed" style={{ borderColor: "var(--series-2)" }} />Fair value (model)</span>
      </div>
    </div>
  );
}

/** A market's detail, kept for the tab so a row opened again shows at once. */
const details = new Map<string, MarketDetail>();

function useDetail(sym: string) {
  const [d, setD] = useState<MarketDetail | null>(() => details.get(sym) ?? null);
  useEffect(() => {
    let stop = false;
    setD(details.get(sym) ?? null);
    const load = () =>
      api<MarketDetail>(`/api/market/${encodeURIComponent(sym)}`)
        .then((x) => {
          details.delete(sym);
          details.set(sym, x);
          if (details.size > 40) details.delete(details.keys().next().value as string);
          if (!stop) setD(x);
        })
        .catch(() => undefined);
    load();
    const id = window.setInterval(load, 30_000);
    return () => {
      stop = true;
      window.clearInterval(id);
    };
  }, [sym]);
  return d;
}

function Kv({ label, children, strong, t }: { label: ReactNode; children: ReactNode; strong?: boolean; t?: "up" | "down" | "flat" }) {
  return (
    <div className={`kv${strong ? " kv-strong" : ""}`}>
      <span>{label}</span>
      <b className={`num ${t ?? ""}`}>{children}</b>
    </div>
  );
}

const sgn = (v: number) => (Math.abs(v) < 0.00005 ? "0.00%" : pct(v));

function gameLine(g: Game, abbr: string, soccer = false) {
  const home = g.home.abbr === abbr;
  const us = home ? g.home : g.away;
  const them = home ? g.away : g.home;
  const where = home ? "vs" : "@";
  if (g.state === "pre") return `${where} ${them.abbr} · ${kickoff(g.ts)}`;
  const res = us.score === null || them.score === null ? "" : us.score > them.score ? "W" : us.score < them.score ? "L" : soccer ? "D" : "T";
  const score = `${us.score ?? "–"}–${them.score ?? "–"}`;
  return g.state === "in" ? `${score} ${where} ${them.abbr} · ${g.shortDetail}` : `${res} ${score} ${where} ${them.abbr}`;
}

/** A Spanish club: points, goal difference, the run and the place in the table. */
function ClubFacts({ m, d }: { m: MarketSummary; d: MarketDetail | null }) {
  const v = d?.valuation as TeamValuation | null | undefined;
  const s = d?.standing;
  if (!d || !v) return <PeekSkeleton />;
  const run = s ? (s.streak > 0 ? `unbeaten in ${s.streak}` : s.streak < 0 ? `${-s.streak} without a win` : "—") : "—";
  return (
    <>
      <h4>How the model gets to {money(m, v.value)}</h4>
      <Kv label="Base valuation">${v.base.toFixed(2)}B</Kv>
      <Kv label={`Record ${s?.record ?? "—"} (W-D-L)`} t={tone(v.recordAdj)}>{sgn(v.recordAdj)}</Kv>
      <Kv label={`Goal difference ${s ? (s.pointDiff > 0 ? "+" : "") + s.pointDiff : "—"}`} t={tone(v.pointDiffAdj)}>{sgn(v.pointDiffAdj)}</Kv>
      <Kv label={`Run: ${run}`} t={tone(v.streakAdj)}>{sgn(v.streakAdj)}</Kv>
      <Kv label={`Place ${s?.seed ? ordinal(s.seed) : "—"}`} t={tone(v.playoffAdj)}>{sgn(v.playoffAdj)}</Kv>
      {Math.abs(v.liveAdj) >= 0.00005 && <Kv label="Live result odds" t={tone(v.liveAdj)}>{sgn(v.liveAdj)}</Kv>}
      <Kv label="Form premium, capped at ±8%" strong t={tone(v.form)}>{sgn(v.form)}</Kv>
      <h4>Games</h4>
      <Kv label="Last game">{d.lastGame ? gameLine(d.lastGame, m.team || m.symbol, true) : "—"}</Kv>
      <Kv label="Next game">{d.nextGame ? gameLine(d.nextGame, m.team || m.symbol, true) : "None scheduled"}</Kv>
    </>
  );
}

/** A Spanish player's transfer value, factor by factor. */
function SoccerFacts({ m, d }: { m: MarketSummary; d: MarketDetail | null }) {
  const v = d?.valuation as SoccerValuation | null | undefined;
  if (!d || !v || typeof v.clubScale !== "number") return <PeekSkeleton />;
  const line = d.player?.season as Record<string, number> | undefined;
  return (
    <>
      <h4>How the model gets to {money(m, v.value)}</h4>
      <div className="formula num">
        <span><small>Output</small>${v.base.toFixed(1)}M</span>×
        <span><small>Club</small>{v.clubScale.toFixed(2)}</span>×
        <span><small>Role</small>{v.role.toFixed(2)}</span>×
        <span><small>Age</small>{v.ageFactor.toFixed(2)}</span>=
        <span><small>Fair value</small>${v.value.toFixed(1)}M</span>
      </div>
      {line && <Kv label="Apps · starts · goals · assists">{`${line.gp ?? 0} · ${line.starts ?? 0} · ${line.goals ?? 0} · ${line.assists ?? 0}`}</Kv>}
      <Kv label={m.pos === "DEF" || m.pos === "GK" ? "Club's goals against a game" : "Goal contributions a game"}>{v.perGame.toFixed(2)}</Kv>
      <Kv label={`Starts ${(v.startsShare * 100).toFixed(0)}% of the club's games`}>{`×${v.role.toFixed(2)}`}</Kv>
      <Kv label={<>Status {m.status !== "Active" && <StatusPill status={m.status} />}</>}>{m.status === "Active" ? "Active" : `×${v.availability.toFixed(2)}`}</Kv>
    </>
  );
}

function TeamFacts({ m, d }: { m: MarketSummary; d: MarketDetail | null }) {
  const v = d?.valuation as TeamValuation | null | undefined;
  const s = d?.standing;
  if (!d || !v) return <PeekSkeleton />;
  const streak = s ? (s.streak > 0 ? `W${s.streak}` : s.streak < 0 ? `L${-s.streak}` : "—") : "—";
  return (
    <>
      <h4>How the model gets to {money(m, v.value)}</h4>
      <Kv label="Base valuation">${v.base.toFixed(2)}B</Kv>
      <Kv label={`Record ${s?.record ?? "—"}`} t={tone(v.recordAdj)}>{sgn(v.recordAdj)}</Kv>
      <Kv label={`Point differential ${s ? (s.pointDiff > 0 ? "+" : "") + s.pointDiff : "—"}`} t={tone(v.pointDiffAdj)}>{sgn(v.pointDiffAdj)}</Kv>
      <Kv label={`Streak ${streak}`} t={tone(v.streakAdj)}>{sgn(v.streakAdj)}</Kv>
      <Kv label={`Playoff seed ${s?.seed && s.seed <= 7 ? `#${s.seed}` : "out"}`} t={tone(v.playoffAdj)}>{sgn(v.playoffAdj)}</Kv>
      {Math.abs(v.liveAdj) >= 0.00005 && <Kv label="Live win odds" t={tone(v.liveAdj)}>{sgn(v.liveAdj)}</Kv>}
      <Kv label="Form premium, capped at ±8%" strong t={tone(v.form)}>{sgn(v.form)}</Kv>
      <h4>Games</h4>
      <Kv label="Last game">{d.lastGame ? gameLine(d.lastGame, m.symbol) : "—"}</Kv>
      <Kv label="Next game">{d.nextGame ? gameLine(d.nextGame, m.symbol) : "None scheduled"}</Kv>
    </>
  );
}

function PlayerFacts({ m, d }: { m: MarketSummary; d: MarketDetail | null }) {
  const v = d?.valuation as PlayerValuation | null | undefined;
  if (!d || !v) return <PeekSkeleton />;
  const p = d.player;
  const note = p?.injuryNote ?? (m.status !== "Active" ? p?.news : null);
  return (
    <>
      <h4>How the model gets to {money(m, v.value)}</h4>
      <div className="formula num">
        <span><small>Market APY</small>${v.apy.toFixed(1)}M</span>×
        <span><small>Prime years</small>{v.effYears.toFixed(2)}</span>×
        <span><small>Availability</small>{v.availability.toFixed(2)}</span>=
        <span><small>Fair value</small>${v.value.toFixed(1)}M</span>
      </div>
      <Kv label="Fantasy points per game, season">{v.ppgSeason.toFixed(1)}</Kv>
      <Kv label="Fantasy points per game, last 5" t={v.ppgLast5 > v.ppgSeason ? "up" : v.ppgLast5 < v.ppgSeason ? "down" : undefined}>{v.ppgLast5.toFixed(1)}</Kv>
      <Kv label={<>Status {m.status !== "Active" && <StatusPill status={m.status} />}</>}>{m.status === "Active" ? "Active" : `×${v.availability.toFixed(2)}`}</Kv>
      {note && <p className="peek-note">{note}</p>}
      {p && p.gameLog.length > 0 && (
        <>
          <h4>Fantasy points, last {Math.min(5, p.gameLog.length)} games</h4>
          <GameLogBars games={p.gameLog} replacement={v.replacement} elite={v.elite} />
        </>
      )}
    </>
  );
}

function PeekSkeleton() {
  return (
    <div style={{ display: "grid", gap: 10 }}>
      {[0, 1, 2, 3, 4].map((i) => (
        <div key={i} className="skeleton" style={{ height: 18 }} />
      ))}
    </div>
  );
}

/** The width of the table's scroll box, so the panel fills what's on screen even when the
 *  table itself is wider and scrolled sideways. */
function useBoxWidth(ref: React.RefObject<HTMLElement | null>) {
  const [w, setW] = useState<number | null>(null);
  useLayoutEffect(() => {
    const box = ref.current?.closest(".tbl-wrap") as HTMLElement | null;
    if (!box) return;
    const set = () => setW(box.clientWidth);
    set();
    const ro = new ResizeObserver(set);
    ro.observe(box);
    return () => ro.disconnect();
  }, [ref]);
  return w;
}

/** The row's drop-down: the chart, why the model values it there, and the way to its market. */
export function MarketPeek({ m, cols, id, onClose }: { m: MarketSummary; cols: number; id: string; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const width = useBoxWidth(ref);
  const d = useDetail(m.symbol);
  const openStats = useSetAtom(advancedStatsAtom);
  const f = m.funding;
  const top = m.kind === "team" ? [...(d?.roster ?? [])].sort((a, b) => b.mark - a.mark).slice(0, 3) : [];

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    if (r.bottom > window.innerHeight || r.bottom > (el.closest(".tbl-wrap")?.getBoundingClientRect().bottom ?? Infinity)) {
      el.scrollIntoView({ block: "nearest", behavior: "smooth" });
    }
  }, []);

  return (
    <tr className="peek-row">
      <td colSpan={cols}>
        <div
          ref={ref}
          id={id}
          className="peek"
          role="region"
          aria-label={`${m.name} at a glance`}
          style={width ? { width } : undefined}
          onKeyDown={(e) => e.key === "Escape" && onClose()}
        >
          <div className="peek-main">
            <div>
              <PeekChart m={m} anchorHistory={d?.anchorHistory ?? []} />
              <p className="peek-meta num">
                <span>24h range {money(m, m.low24h)} – {money(m, m.high24h)}</span>
                <span>24h volume {compactUsd(m.volume24h)}</span>
                <span>
                  Funding <b className={f.predicted >= 0 ? "down" : "up"}>{rate(f.predicted)}</b> per {intervalLabel(f.intervalSecs)}, next in {countdown(f.nextTs)}
                </span>
                <span>Up to {m.maxLeverage}× leverage</span>
              </p>
            </div>
            <div className="peek-facts">{m.kind === "team" ? (m.league === "spain" ? <ClubFacts m={m} d={d} /> : <TeamFacts m={m} d={d} />) : m.league === "spain" ? <SoccerFacts m={m} d={d} /> : <PlayerFacts m={m} d={d} />}</div>
          </div>
          <div className="peek-foot">
            {top.length > 0 && (
              <div className="peek-roster">
                <span className="dim">Top players</span>
                {top.map((p) => (
                  <a key={p.symbol} href={href("trade", p.symbol)} className="peek-player" onClick={(e) => e.stopPropagation()}>
                    <PlayerMark name={p.name} team={m.team || m.symbol} src={p.image} size={28} league={m.league} />
                    <span>{p.name} <small className="dim">{p.pos}</small></span>
                    <b className="num">${p.mark.toFixed(1)}M</b>
                  </a>
                ))}
              </div>
            )}
            {m.kind === "player" && m.league !== "college" && (
              <a href={href("trade", m.team)} className="peek-team-link" onClick={(e) => e.stopPropagation()}>
                {m.team} {m.league === "spain" ? "club" : "franchise"} market
              </a>
            )}
            <div className="peek-actions">
              <button className="btn btn-sm btn-ghost" onClick={() => openStats(m.symbol)}>
                Advanced stats
              </button>
              <a className="btn btn-sm btn-primary" href={href("trade", m.symbol)}>
                Go to market <span aria-hidden="true">→</span>
              </a>
            </div>
          </div>
        </div>
      </td>
    </tr>
  );
}

/** The chevron at the end of a row that opens. */
export function PeekCaret({ open }: { open: boolean }) {
  return (
    <svg className={`peek-caret${open ? " open" : ""}`} width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
      <path d="M4 6l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
