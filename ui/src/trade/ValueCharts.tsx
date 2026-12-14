import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import type { SeasonValue } from "../api/types";

const H = 260;
const PAD = { l: 58, r: 20, t: 18, b: 30 };
const IH = H - PAD.t - PAD.b;

/** The chart draws at its real width, so its 12px labels stay 12px on a phone. */
function useWidth(): [RefObject<HTMLDivElement | null>, number] {
  const ref = useRef<HTMLDivElement>(null);
  const [w, setW] = useState(760);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setW(Math.max(300, Math.round(e.contentRect.width))));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, w];
}

const money = (v: number) => (v === 0 ? "$0" : v >= 100 ? `$${v.toFixed(0)}M` : `$${v.toFixed(1)}M`);

/** The hover box for a point at (x, y) in chart units: centred over the point, but slid
 *  inward so it never runs past the chart's left or right edge, and dropped below the
 *  point when there is no room above it. It measures itself before it shows. */
function Tip({ x, y, W, children }: { x: number; y: number; W: number; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    const box = el?.parentElement;
    if (!el || !box) return;
    const scale = box.clientWidth / W;
    const px = x * scale;
    const py = y * scale;
    const tw = el.offsetWidth;
    const th = el.offsetHeight;
    const left = Math.round(Math.min(Math.max(px - tw / 2, 0), box.clientWidth - tw));
    const top = Math.round(py - th - 14 >= 0 ? py - th - 14 : py + 14);
    setPos((p) => (p && p.left === left && p.top === top ? p : { left, top }));
  });
  return (
    <div ref={ref} className="vtip" style={pos ? { left: pos.left, top: pos.top } : { left: 0, top: 0, visibility: "hidden" }}>
      {children}
    </div>
  );
}

/** Four round y gridlines between 0 (or a floor) and the top. */
function ticks(lo: number, hi: number): number[] {
  const span = hi - lo || 1;
  const raw = span / 4;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((k) => k * mag).find((s) => s >= raw) ?? raw;
  const out: number[] = [];
  for (let v = Math.ceil(lo / step) * step; v <= hi + 1e-9; v += step) out.push(v);
  return out;
}

/** A player season's hover lines. */
function playerTip(r: SeasonValue) {
  return (
    <>
      <b>{r.season} · {r.team}</b>
      <span>Model value <b className="num">{money(r.value)}</b></span>
      <span>{r.gp} games · {r.ppg.toFixed(1)} fantasy pts/game</span>
      <span>Production score {r.z.toFixed(2)} · age {r.age.toFixed(0)}</span>
    </>
  );
}

type Row = { season: string | number; value: number };

/** What the model would have paid for each season, one point per season, the current one
 *  in the accent. Hover a season for its line. `zero` starts the axis at $0 (a player's
 *  value); a franchise's moves within a few percent of its base, so its axis fits the data.
 *  `ring` circles the seasons it picks (a franchise's titles). */
export function SeasonValueChart<T extends Row>({
  rows,
  fmt = money,
  tip,
  zero = true,
  ring,
}: {
  rows: T[];
  fmt?: (v: number) => string;
  tip?: (r: T) => ReactNode;
  zero?: boolean;
  ring?: (r: T) => boolean;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const [box, W] = useWidth();
  const IW = W - PAD.l - PAD.r;
  const { pts, yTicks, y } = useMemo(() => {
    const vals = rows.map((r) => r.value);
    let lo = 0;
    let hi = Math.max(...vals, 1) * 1.12;
    if (!zero) {
      const a = Math.min(...vals);
      const b = Math.max(...vals);
      const pad = (b - a || b * 0.02) * 0.18;
      lo = a - pad;
      hi = b + pad * 1.6;
    }
    const y = (v: number) => PAD.t + IH - ((v - lo) / (hi - lo)) * IH;
    const x = (i: number) => PAD.l + (rows.length === 1 ? IW / 2 : (i / (rows.length - 1)) * IW);
    return { pts: rows.map((r, i) => ({ x: x(i), y: y(r.value), r })), yTicks: ticks(lo, hi).filter((t) => t >= lo && t < hi), y };
  }, [rows, IW, zero]);
  if (rows.length === 0) return null;
  const line = pts.map((p, i) => `${i ? "L" : "M"}${p.x.toFixed(1)} ${p.y.toFixed(1)}`).join("");
  const area = `${line}L${pts[pts.length - 1].x.toFixed(1)} ${PAD.t + IH}L${pts[0].x.toFixed(1)} ${PAD.t + IH}Z`;
  const best = pts.reduce((a, b) => (b.r.value > a.r.value ? b : a), pts[0]);
  const last = pts[pts.length - 1];
  const h = hover !== null ? pts[hover] : null;
  const colW = IW / Math.max(1, rows.length - 1);
  // year labels: as many as fit at 44px apart, counted back from the latest season
  const every = Math.max(1, Math.ceil(44 / colW));
  const showTip = tip ?? ((r: T) => playerTip(r as unknown as SeasonValue));

  return (
    <div className="vchart" ref={box}>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label={`Model value by season, from ${fmt(pts[0].r.value)} in ${pts[0].r.season} to ${fmt(last.r.value)} in ${last.r.season}`}>
        {yTicks.map((t) => (
          <g key={t}>
            <line className="vgrid" x1={PAD.l} x2={W - PAD.r} y1={y(t)} y2={y(t)} />
            <text className="vaxis" x={PAD.l - 10} y={y(t) + 4} textAnchor="end">{fmt(t)}</text>
          </g>
        ))}
        <path className="varea" d={area} />
        <path className="vline-model" d={line} />
        {pts.map((p, i) => (
          <text key={p.r.season} className="vaxis" x={p.x} y={H - 8} textAnchor="middle">{(rows.length - 1 - i) % every === 0 ? p.r.season : ""}</text>
        ))}
        {ring && pts.filter((p) => ring(p.r)).map((p) => <circle key={`ring-${p.r.season}`} className="vring" cx={p.x} cy={p.y} r={9.5} />)}
        {pts.map((p, i) => (
          <circle key={p.r.season} cx={p.x} cy={p.y} r={i === pts.length - 1 ? 6 : hover === i ? 5.5 : 4} className={i === pts.length - 1 ? "vdot vdot-now" : "vdot"} />
        ))}
        {/* direct labels on the peak and the current season only */}
        <text className="vlabel" x={best.x} y={best.y - 14} textAnchor="middle">{fmt(best.r.value)}</text>
        {last !== best && <text className="vlabel vlabel-now" x={last.x} y={last.y - 14} textAnchor="middle">{fmt(last.r.value)}</text>}
        {h && <line className="vcross" x1={h.x} x2={h.x} y1={PAD.t} y2={PAD.t + IH} />}
        {pts.map((p, i) => (
          <rect key={p.r.season} x={p.x - colW / 2} y={PAD.t} width={colW} height={IH + PAD.b} fill="transparent" onMouseEnter={() => setHover(i)} onMouseLeave={() => setHover(null)} />
        ))}
      </svg>
      {h && (
        <Tip x={h.x} y={h.y} W={W}>
          {showTip(h.r)}
        </Tip>
      )}
    </div>
  );
}

/** The market as traded here: the mark, and the oracle's fair value as a dashed step line.
 *  Hover for the price at any point. */
export function TradedChart({ mark, fair, dp }: { mark: [number, number][]; fair: [number, number][]; dp: number }) {
  const [hover, setHover] = useState<number | null>(null);
  const [box, W] = useWidth();
  const IW = W - PAD.l - PAD.r;
  const geo = useMemo(() => {
    if (mark.length < 2) return null;
    const t0 = mark[0][0];
    const t1 = Math.max(mark[mark.length - 1][0], fair.length ? fair[fair.length - 1][0] : 0);
    const vals = [...mark.map((p) => p[1]), ...fair.map((p) => p[1])];
    let lo = Math.min(...vals);
    let hi = Math.max(...vals);
    const pad = (hi - lo || hi * 0.01) * 0.12;
    lo -= pad;
    hi += pad;
    const x = (t: number) => PAD.l + ((t - t0) / Math.max(1, t1 - t0)) * IW;
    const y = (v: number) => PAD.t + IH - ((v - lo) / (hi - lo)) * IH;
    const path = mark.map((p, i) => `${i ? "L" : "M"}${x(p[0]).toFixed(1)} ${y(p[1]).toFixed(1)}`).join("");
    // fair value holds until the oracle moves it: a step line
    const fp = fair.filter((p) => p[0] >= t0 - 1);
    const fairPath = fp.map((p, i) => (i ? `H${x(p[0]).toFixed(1)}V${y(p[1]).toFixed(1)}` : `M${x(Math.max(p[0], t0)).toFixed(1)} ${y(p[1]).toFixed(1)}`)).join("") + (fp.length ? `H${x(t1).toFixed(1)}` : "");
    const xt = [0, 1, 2, 3].map((k) => t0 + ((t1 - t0) * k) / 3);
    return { x, y, path, fairPath, yTicks: ticks(lo, hi).filter((t) => t > lo && t < hi), xt, t1 };
  }, [mark, fair, IW]);
  if (!geo) return <div className="vempty dim" ref={box}>Not enough trading yet to draw a line.</div>;
  const h = hover !== null ? mark[hover] : null;
  const fairAt = (t: number) => {
    let v = fair[0]?.[1];
    for (const p of fair) if (p[0] <= t) v = p[1];
    return v;
  };
  const span = geo.t1 - mark[0][0];
  const fmtT = (t: number) =>
    new Date(t * 1000).toLocaleString([], span > 2 * 86400 ? { month: "short", day: "numeric" } : { hour: "2-digit", minute: "2-digit" });
  const onMove = (e: React.MouseEvent<SVGRectElement>) => {
    const box = e.currentTarget.getBoundingClientRect();
    const t = mark[0][0] + ((e.clientX - box.left) / box.width) * (geo.t1 - mark[0][0]);
    let best = 0;
    for (let i = 1; i < mark.length; i++) if (Math.abs(mark[i][0] - t) < Math.abs(mark[best][0] - t)) best = i;
    setHover(best);
  };

  return (
    <div className="vchart" ref={box}>
      <svg viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Traded price since listing, with the model's fair value">
        {geo.yTicks.map((t) => (
          <g key={t}>
            <line className="vgrid" x1={PAD.l} x2={W - PAD.r} y1={geo.y(t)} y2={geo.y(t)} />
            <text className="vaxis" x={PAD.l - 10} y={geo.y(t) + 4} textAnchor="end">{t.toFixed(dp)}</text>
          </g>
        ))}
        {geo.xt.map((t, i) => (
          <text key={i} className="vaxis" x={geo.x(t)} y={H - 8} textAnchor={i === 0 ? "start" : i === 3 ? "end" : "middle"}>{fmtT(t)}</text>
        ))}
        <path className="vline-fair" d={geo.fairPath} />
        <path className="vline-mark" d={geo.path} />
        {h && (
          <>
            <line className="vcross" x1={geo.x(h[0])} x2={geo.x(h[0])} y1={PAD.t} y2={PAD.t + IH} />
            <circle className="vdot vdot-mark" cx={geo.x(h[0])} cy={geo.y(h[1])} r={4.5} />
          </>
        )}
        <rect x={PAD.l} y={PAD.t} width={IW} height={IH} fill="transparent" onMouseMove={onMove} onMouseLeave={() => setHover(null)} />
      </svg>
      {h && (
        <Tip x={geo.x(h[0])} y={geo.y(h[1])} W={W}>
          <b>{new Date(h[0] * 1000).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })}</b>
          <span>Traded <b className="num">{h[1].toFixed(dp)}</b></span>
          {fairAt(h[0]) !== undefined && <span>Fair value <b className="num">{fairAt(h[0])!.toFixed(dp)}</b></span>}
        </Tip>
      )}
    </div>
  );
}
