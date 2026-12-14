import { useAtomValue } from "jotai";
import {
  CandlestickSeries,
  ColorType,
  CrosshairMode,
  HistogramSeries,
  LineSeries,
  LineStyle,
  LineType,
  createChart,
  type IChartApi,
  type ISeriesApi,
  type UTCTimestamp,
} from "lightweight-charts";
import { useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import type { MarketSummary } from "../api/types";
import { price as fmtPrice, qty as fmtQty } from "../lib/format";
import { themeAtom } from "../state/atoms";

const TFS = [
  { label: "1m", tf: 60 },
  { label: "5m", tf: 300 },
  { label: "15m", tf: 900 },
  { label: "1h", tf: 3600 },
  { label: "4h", tf: 14400 },
  { label: "1D", tf: 86400 },
];

type Row = [number, number, number, number, number, number, number];

interface Hover {
  o: number;
  h: number;
  l: number;
  c: number;
  i: number;
  v: number;
}

function cssVar(name: string) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** Mark candles, the published index, and the model fair value (the oracle
 *  anchor) on one price axis — all three are the same unit, so one axis. */
export function PriceChart({ market, anchorHistory }: { market: MarketSummary; anchorHistory: [number, number][] }) {
  const host = useRef<HTMLDivElement>(null);
  const chart = useRef<IChartApi | null>(null);
  const candles = useRef<ISeriesApi<"Candlestick"> | null>(null);
  const indexLine = useRef<ISeriesApi<"Line"> | null>(null);
  const fairLine = useRef<ISeriesApi<"Line"> | null>(null);
  const volume = useRef<ISeriesApi<"Histogram"> | null>(null);
  const last = useRef<Row | null>(null);
  const [tf, setTf] = useState(60);
  const [hover, setHover] = useState<Hover | null>(null);
  const [count, setCount] = useState<number | null>(null);
  const theme = useAtomValue(themeAtom);
  const dp = market.kind === "team" ? 3 : 2;
  const sym = market.symbol;

  // chart lifecycle — rebuilt when the theme or market precision changes
  useEffect(() => {
    if (!host.current) return;
    const text = cssVar("--text-3");
    const grid = cssVar("--border");
    const up = cssVar("--up");
    const down = cssVar("--down");
    const c = createChart(host.current, {
      autoSize: true,
      layout: { background: { type: ColorType.Solid, color: "transparent" }, textColor: text, fontFamily: cssVar("--font-num"), fontSize: 11, attributionLogo: false },
      grid: { vertLines: { color: grid }, horzLines: { color: grid } },
      rightPriceScale: { borderColor: grid, scaleMargins: { top: 0.08, bottom: 0.22 } },
      timeScale: { borderColor: grid, timeVisible: true, secondsVisible: false, rightOffset: 4 },
      crosshair: { mode: CrosshairMode.Normal },
      localization: { priceFormatter: (p: number) => fmtPrice(p, dp) },
    });
    candles.current = c.addSeries(CandlestickSeries, {
      upColor: up,
      downColor: down,
      wickUpColor: up,
      wickDownColor: down,
      borderVisible: false,
      priceFormat: { type: "price", precision: dp, minMove: 1 / 10 ** dp },
    });
    indexLine.current = c.addSeries(LineSeries, {
      color: cssVar("--series-1"),
      lineWidth: 2,
      priceLineVisible: false,
      lastValueVisible: false,
      crosshairMarkerVisible: false,
    });
    fairLine.current = c.addSeries(LineSeries, {
      color: cssVar("--series-2"),
      lineWidth: 2,
      lineStyle: LineStyle.Dashed,
      lineType: LineType.WithSteps,
      priceLineVisible: false,
      lastValueVisible: true,
      crosshairMarkerVisible: false,
    });
    volume.current = c.addSeries(HistogramSeries, {
      priceScaleId: "vol",
      priceFormat: { type: "volume" },
      color: cssVar("--border-strong"),
      lastValueVisible: false,
      priceLineVisible: false,
    });
    c.priceScale("vol").applyOptions({ scaleMargins: { top: 0.84, bottom: 0 } });
    c.subscribeCrosshairMove((p) => {
      const bar = p.seriesData.get(candles.current!) as { open: number; high: number; low: number; close: number } | undefined;
      const ix = p.seriesData.get(indexLine.current!) as { value: number } | undefined;
      const vol = p.seriesData.get(volume.current!) as { value: number } | undefined;
      if (!bar || !("open" in bar)) return setHover(null);
      setHover({ o: bar.open, h: bar.high, l: bar.low, c: bar.close, i: ix?.value ?? 0, v: vol?.value ?? 0 });
    });
    chart.current = c;
    last.current = null;
    return () => {
      c.remove();
      chart.current = null;
    };
  }, [theme, dp, sym]);

  // history: refetch on market/timeframe change and periodically
  useEffect(() => {
    let stop = false;
    let first = true;
    const load = async () => {
      try {
        const r = await api<{ candles: Row[] }>(`/api/candles?market=${encodeURIComponent(sym)}&tf=${tf}&limit=600`);
        if (stop || !candles.current) return;
        const rows = r.candles;
        candles.current.setData(rows.map((x) => ({ time: x[0] as UTCTimestamp, open: x[1], high: x[2], low: x[3], close: x[4] })));
        indexLine.current?.setData(rows.map((x) => ({ time: x[0] as UTCTimestamp, value: x[5] })));
        volume.current?.setData(rows.map((x) => ({ time: x[0] as UTCTimestamp, value: x[6], color: x[4] >= x[1] ? "rgba(52,210,123,.35)" : "rgba(255,93,93,.35)" })));
        last.current = rows.length ? rows[rows.length - 1] : null;
        setCount(rows.length);
        if (first) {
          chart.current?.timeScale().fitContent();
          if (rows.length > 120) chart.current?.timeScale().setVisibleLogicalRange({ from: rows.length - 120, to: rows.length + 4 });
          first = false;
        }
      } catch {
        /* keep the last data on screen */
      }
    };
    load();
    const id = window.setInterval(load, tf <= 300 ? 15_000 : 60_000);
    return () => {
      stop = true;
      window.clearInterval(id);
    };
  }, [sym, tf, theme]);

  // fair value: the oracle anchor as a step line across the visible history
  useEffect(() => {
    const s = fairLine.current;
    if (!s) return;
    const now = Math.floor(Date.now() / 1000);
    const pts = new Map<number, number>();
    for (const [ts, v] of anchorHistory) pts.set(ts - (ts % tf), v);
    pts.set(now - (now % tf), market.anchor);
    const data = [...pts.entries()].sort((a, b) => a[0] - b[0]).map(([t, v]) => ({ time: t as UTCTimestamp, value: v }));
    s.setData(data);
  }, [anchorHistory, market.anchor, tf, theme, sym]);

  // live: roll the last candle with the streaming mark
  useEffect(() => {
    const s = candles.current;
    if (!s || !market.mark) return;
    const now = Math.floor(Date.now() / 1000);
    const bucket = now - (now % tf);
    const prev = last.current;
    let row: Row;
    if (prev && prev[0] === bucket) {
      row = [bucket, prev[1], Math.max(prev[2], market.mark), Math.min(prev[3], market.mark), market.mark, market.index, prev[6]];
    } else if (!prev || bucket > prev[0]) {
      const o = prev ? prev[4] : market.mark;
      row = [bucket, o, Math.max(o, market.mark), Math.min(o, market.mark), market.mark, market.index, 0];
    } else return;
    last.current = row;
    s.update({ time: row[0] as UTCTimestamp, open: row[1], high: row[2], low: row[3], close: row[4] });
    indexLine.current?.update({ time: row[0] as UTCTimestamp, value: market.index });
  }, [market.mark, market.index, tf]);

  const h = hover;
  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      <div style={{ display: "flex", alignItems: "center", gap: 12, padding: "8px 12px", borderBottom: "1px solid var(--border)", flexWrap: "wrap" }}>
        <div className="seg" role="group" aria-label="Candle timeframe">
          {TFS.map((t) => (
            <button key={t.tf} aria-pressed={tf === t.tf} onClick={() => setTf(t.tf)}>
              {t.label}
            </button>
          ))}
        </div>
        <div className="chart-legend" style={{ display: "flex", gap: 14, fontSize: 12, color: "var(--text-2)", flexWrap: "wrap" }}>
          <span><i className="lg-swatch" style={{ background: "linear-gradient(90deg,var(--up) 50%,var(--down) 50%)" }} /> Mark</span>
          <span><i className="lg-swatch" style={{ background: "var(--series-1)" }} /> Oracle</span>
          <span><i className="lg-swatch dashed" style={{ borderColor: "var(--series-2)" }} /> Fair value (model)</span>
        </div>
        <div className="num" style={{ marginLeft: "auto", fontSize: 11.5, color: "var(--text-2)", display: "flex", gap: 10 }}>
          {h ? (
            <>
              <span>O {fmtPrice(h.o, dp)}</span>
              <span>H {fmtPrice(h.h, dp)}</span>
              <span>L {fmtPrice(h.l, dp)}</span>
              <span className={h.c >= h.o ? "up" : "down"}>C {fmtPrice(h.c, dp)}</span>
              <span style={{ color: "var(--series-1)" }}>Idx {fmtPrice(h.i, dp)}</span>
              <span>Vol {fmtQty(h.v)}</span>
            </>
          ) : (
            <span className="dim chart-hint">Point at a candle for OHLC</span>
          )}
        </div>
      </div>
      <div style={{ position: "relative", flex: 1, minHeight: 0 }}>
        <div ref={host} style={{ position: "absolute", inset: 0 }} />
        {count === 0 && (
          <div className="empty" style={{ position: "absolute", inset: 0, display: "grid", placeContent: "center", pointerEvents: "none" }}>
            <b>No candles yet for this timeframe</b>
            Trading history builds up as the market runs — try 1m.
          </div>
        )}
      </div>
    </div>
  );
}
