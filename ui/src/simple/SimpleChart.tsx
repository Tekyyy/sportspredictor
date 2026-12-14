import { useAtomValue } from "jotai";
import { AreaSeries, ColorType, CrosshairMode, createChart, type IChartApi, type ISeriesApi, type UTCTimestamp } from "lightweight-charts";
import { useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import { pct, tone, valuation } from "../lib/format";
import { marketMapAtom, themeAtom } from "../state/atoms";
import { CHART_RANGES, daysReachFurther, liveWindow, rangeLabel, type Pt } from "./calc";

/** Opens on the past day. */
const DEFAULT_RANGE = 2;

type Row = [number, number, number, number, number, ...number[]];

/** "#c8f169" at 0.2 → "rgba(200, 241, 105, 0.2)"; canvas gradients need plain colours. */
export function rgba(hex: string, a: number): string {
  const h = /^#?([0-9a-f]{6})$/i.exec(hex)?.[1];
  if (!h) return `rgba(200, 241, 105, ${a})`;
  const n = parseInt(h, 16);
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
}

/** Live prices seen per market, one per second, kept for 10 minutes: the "past minute" line.
 *  Module-level, so switching ranges or markets doesn't lose what was already seen. */
const ticks = new Map<string, Pt[]>();
function recordTick(symbol: string, value: number) {
  const now = Math.floor(Date.now() / 1000);
  const list = ticks.get(symbol) ?? [];
  if (list.length && list[list.length - 1].time === now) list[list.length - 1] = { time: now, value };
  else list.push({ time: now, value });
  while (list.length && list[0].time < now - 600) list.shift();
  ticks.set(symbol, list);
}

const toSeries = (pts: Pt[]) => pts.map((p) => ({ time: p.time as UTCTimestamp, value: p.value }));

/** One price line over a chosen range: no grid, no candles, the change over the range beside it. */
export function SimpleChart({ symbol }: { symbol: string }) {
  const markets = useAtomValue(marketMapAtom);
  const theme = useAtomValue(themeAtom);
  const m = markets.get(symbol);
  const host = useRef<HTMLDivElement>(null);
  const chart = useRef<IChartApi | null>(null);
  const series = useRef<ISeriesApi<"Area"> | null>(null);
  const lastTime = useRef<number>(0);
  /** the candle size on screen (1Y and Lifetime may show hours instead of days) */
  const tfUsed = useRef<number>(0);
  /** the past minute's starting points from the server (each minute's open and close) */
  const seed = useRef<Pt[]>([]);
  const [range, setRange] = useState(DEFAULT_RANGE);
  const [first, setFirst] = useState<Pt | null>(null);
  const kind = m?.kind ?? "team";
  const dp = m?.priceDp ?? 2;
  const r = CHART_RANGES[range];
  const live = r.tf === 0;

  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const css = getComputedStyle(el);
    const v = (n: string) => css.getPropertyValue(n).trim();
    const accent = v("--s-accent");
    const shape = { kind, priceDp: dp };
    const c = createChart(el, {
      autoSize: true,
      layout: { background: { type: ColorType.Solid, color: "transparent" }, textColor: v("--s-muted"), fontFamily: v("--s-font"), fontSize: 12, attributionLogo: false },
      grid: { vertLines: { visible: false }, horzLines: { visible: false } },
      rightPriceScale: { borderVisible: false, scaleMargins: { top: 0.12, bottom: 0.06 } },
      timeScale: { borderVisible: false, timeVisible: true, secondsVisible: false, fixLeftEdge: true, fixRightEdge: true },
      crosshair: {
        mode: CrosshairMode.Magnet,
        vertLine: { color: v("--s-line-strong"), labelBackgroundColor: v("--s-surface-2") },
        horzLine: { visible: false, labelVisible: true, labelBackgroundColor: v("--s-surface-2") },
      },
      handleScroll: false,
      handleScale: false,
      localization: { priceFormatter: (p: number) => valuation(shape, p) },
    });
    series.current = c.addSeries(AreaSeries, {
      lineColor: accent,
      lineWidth: 2,
      topColor: rgba(accent, 0.22),
      bottomColor: rgba(accent, 0),
      priceLineVisible: false,
      lastValueVisible: true,
      crosshairMarkerRadius: 4,
      // at least ±1% of the price on screen, so a quiet day reads as quiet
      autoscaleInfoProvider: (base: () => { priceRange: { minValue: number; maxValue: number } } | null) => {
        const r = base();
        if (!r) return r;
        const { minValue, maxValue } = r.priceRange;
        const mid = (minValue + maxValue) / 2;
        const half = Math.max((maxValue - minValue) / 2, mid * 0.01);
        return { ...r, priceRange: { minValue: mid - half, maxValue: mid + half } };
      },
    });
    chart.current = c;
    return () => {
      c.remove();
      chart.current = null;
      series.current = null;
    };
  }, [theme, kind, dp]);

  // every live price is kept, so the past minute is ready whenever it's picked
  useEffect(() => {
    if (m?.mark) recordTick(symbol, m.mark);
  }, [symbol, m?.mark]);

  /** Redraws the past minute from the server's seed and the live prices. */
  const drawLive = () => {
    const s = series.current;
    if (!s) return;
    const pts = liveWindow([...seed.current, ...(ticks.get(symbol) ?? [])], Math.floor(Date.now() / 1000), 60);
    s.setData(toSeries(pts));
    lastTime.current = pts.length ? pts[pts.length - 1].time : 0;
    setFirst(pts[0] ?? null);
    chart.current?.timeScale().fitContent();
  };

  useEffect(() => {
    let stop = false;
    setFirst(null);
    seed.current = [];
    tfUsed.current = 0;
    chart.current?.applyOptions({ timeScale: { secondsVisible: live } });
    const load = async () => {
      try {
        if (live) {
          // this minute's and the last two minutes' candles: each one's open, and the finished ones' close
          const res = await api<{ candles: Row[] }>(`/api/candles?market=${encodeURIComponent(symbol)}&tf=60&limit=3`);
          if (stop) return;
          const bucket = Math.floor(Date.now() / 60000) * 60;
          seed.current = res.candles.flatMap((x) => (x[0] < bucket ? [{ time: x[0], value: x[1] }, { time: x[0] + 59, value: x[4] }] : [{ time: x[0], value: x[1] }]));
          drawLive();
          return;
        }
        const fetchPts = async (tf: number, limit: number) => {
          const res = await api<{ candles: Row[] }>(`/api/candles?market=${encodeURIComponent(symbol)}&tf=${tf}&limit=${limit}`);
          return res.candles.map((x) => ({ time: x[0], value: x[4] }));
        };
        const now = Math.floor(Date.now() / 1000);
        let all = await fetchPts(r.tf, r.limit);
        let tf = r.tf;
        // a young market's few days read better as hours, until the days reach further back
        if (r.fine && !daysReachFurther(all, now)) {
          all = await fetchPts(r.fine.tf, r.fine.limit);
          tf = r.fine.tf;
        }
        if (stop || !series.current) return;
        tfUsed.current = tf;
        const since = r.secs === null ? 0 : now - r.secs;
        const pts = all.filter((p) => p.time >= since);
        series.current.setData(toSeries(pts));
        lastTime.current = pts.length ? pts[pts.length - 1].time : 0;
        setFirst(pts[0] ?? null);
        chart.current?.timeScale().fitContent();
      } catch {
        /* keep what is on screen */
      }
    };
    load();
    const id = window.setInterval(load, live ? 60_000 : r.tf <= 300 ? 15_000 : 60_000);
    return () => {
      stop = true;
      window.clearInterval(id);
    };
    // drawLive reads refs only; the range and market are the inputs
  }, [symbol, range, theme]);

  // the live price moves the line: a new point each second on the past minute, else the last bucket
  useEffect(() => {
    const s = series.current;
    if (!s || !m?.mark) return;
    if (live) return drawLive();
    if (!lastTime.current || !tfUsed.current) return;
    const now = Math.floor(Date.now() / 1000);
    const bucket = now - (now % tfUsed.current);
    if (bucket < lastTime.current) return;
    s.update({ time: bucket as UTCTimestamp, value: m.mark });
    lastTime.current = bucket;
  }, [m?.mark, range]);

  const change = first && m ? m.mark / first.value - 1 : null;
  const over = first ? rangeLabel(r.secs, Date.now() / 1000 - first.time) : "";

  return (
    <section className="s-chart" aria-label="Price chart">
      <div className="s-chart__bar">
        <span className={`s-change ${change === null ? "flat" : tone(parseFloat((change * 100).toFixed(2)))}`}>
          {change === null ? " " : `${pct(change)} ${over}`}
        </span>
        <div className="s-seg s-seg--sm" role="group" aria-label="Chart range">
          {CHART_RANGES.map((x, i) => (
            <button key={x.label} type="button" aria-pressed={range === i} aria-label={x.name} title={x.name} onClick={() => setRange(i)}>
              {x.label}
            </button>
          ))}
        </div>
      </div>
      <div className="s-chart__plot" ref={host} />
    </section>
  );
}
