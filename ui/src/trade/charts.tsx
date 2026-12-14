import { useEffect, useRef, useState } from "react";
import type { GameLogEntry } from "../api/types";

/** Width of a container in CSS px, so SVG charts draw at 1:1 instead of
 *  scaling their text and markers. */
function useWidth<T extends HTMLElement>(fallback: number) {
  const ref = useRef<T>(null);
  const [w, setW] = useState(fallback);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setW(Math.max(160, Math.round(e.contentRect.width))));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, w] as const;
}

/** Season fair-value path of a franchise, one point per game. Single series:
 *  no legend; the card title names it. Hover shows the game. */
export function ValuePathChart({ points, height = 150 }: { points: { ts: number; value: number; label: string }[]; height?: number }) {
  const ref = useRef<SVGSVGElement>(null);
  const [box, W] = useWidth<HTMLDivElement>(320);
  const [hi, setHi] = useState<number | null>(null);
  const H = height;
  const pad = { l: 44, r: 12, t: 12, b: 20 };
  if (points.length < 2) return <div ref={box} className="empty">The season path appears after the first game.</div>;
  const vals = points.map((p) => p.value);
  const min = Math.min(...vals);
  const max = Math.max(...vals);
  const span = max - min || max * 0.01;
  const lo = min - span * 0.15;
  const hi_ = max + span * 0.15;
  const x = (i: number) => pad.l + (i / (points.length - 1)) * (W - pad.l - pad.r);
  const y = (v: number) => pad.t + (1 - (v - lo) / (hi_ - lo)) * (H - pad.t - pad.b);
  const path = points.map((p, i) => `${i ? "L" : "M"}${x(i).toFixed(1)},${y(p.value).toFixed(1)}`).join(" ");
  const ticks = [lo + (hi_ - lo) * 0.15, (lo + hi_) / 2, hi_ - (hi_ - lo) * 0.15];

  const onMove = (e: React.PointerEvent) => {
    const r = ref.current!.getBoundingClientRect();
    const px = ((e.clientX - r.left) / r.width) * W;
    let best = 0;
    for (let i = 0; i < points.length; i++) if (Math.abs(x(i) - px) < Math.abs(x(best) - px)) best = i;
    setHi(best);
  };
  const h = hi !== null ? points[hi] : null;
  return (
    <div ref={box} style={{ position: "relative" }}>
      <svg ref={ref} viewBox={`0 0 ${W} ${H}`} width={W} height={H} style={{ display: "block" }} onPointerMove={onMove} onPointerLeave={() => setHi(null)} role="img" aria-label="Fair value by game this season">
        {ticks.map((t) => (
          <g key={t}>
            <line x1={pad.l} x2={W - pad.r} y1={y(t)} y2={y(t)} stroke="var(--border)" strokeWidth={1} />
            <text x={pad.l - 6} y={y(t) + 3} textAnchor="end" fontSize={10} fill="var(--text-3)" fontFamily="var(--font-num)">
              {t.toFixed(2)}
            </text>
          </g>
        ))}
        <path d={path} fill="none" stroke="var(--series-2)" strokeWidth={2} strokeLinejoin="round" />
        {points.map((p, i) => {
          const res = p.label.split(" ")[2];
          return <circle key={p.ts} cx={x(i)} cy={y(p.value)} r={hi === i ? 5 : 3.5} fill={res === "W" ? "var(--up)" : res === "L" ? "var(--down)" : "var(--text-3)"} stroke="var(--surface-1)" strokeWidth={2} />;
        })}
        {hi !== null && <line x1={x(hi)} x2={x(hi)} y1={pad.t} y2={H - pad.b} stroke="var(--border-strong)" strokeDasharray="3 3" />}
      </svg>
      {h && hi !== null && (
        <div className="tooltip" style={{ left: `${(x(hi) / W) * 100}%`, top: 0, transform: `translateX(${hi > points.length / 2 ? "-105%" : "8px"})` }}>
          <b>{h.label}</b>
          <div className="num">${h.value.toFixed(3)}B fair value</div>
        </div>
      )}
    </div>
  );
}

/** Fantasy points in the most recent games (oldest → newest). */
export function GameLogBars({ games, replacement, elite }: { games: GameLogEntry[]; replacement: number; elite: number }) {
  const [hi, setHi] = useState<number | null>(null);
  const [box, W] = useWidth<HTMLDivElement>(300);
  const data = [...games].slice(0, 5).reverse();
  if (data.length === 0) return <div ref={box} className="empty">No games logged yet this season.</div>;
  const H = 120;
  // the reference lines are named in the left margin, where no bar can cover them
  const pad = { l: 92, r: 8, t: 16, b: 22 };
  const max = Math.max(elite * 1.15, ...data.map((d) => d.fpts));
  const bw = (W - pad.l - pad.r) / data.length;
  const y = (v: number) => pad.t + (1 - Math.max(0, v) / max) * (H - pad.t - pad.b);
  return (
    <div ref={box} style={{ position: "relative" }}>
      <svg viewBox={`0 0 ${W} ${H}`} width={W} height={H} style={{ display: "block" }} role="img" aria-label="Fantasy points in recent games">
        {[{ v: replacement, l: "replacement" }, { v: elite, l: "elite" }].map((r) => (
          <g key={r.l}>
            <line x1={pad.l} x2={W - pad.r} y1={y(r.v)} y2={y(r.v)} stroke="var(--border-strong)" strokeDasharray="4 4" />
            <text x={pad.l - 8} y={y(r.v) + 4} textAnchor="end" fontSize={12} fill="var(--text-3)">
              {r.l} {r.v}
            </text>
          </g>
        ))}
        {data.map((d, i) => {
          const x0 = pad.l + i * bw + bw * 0.22;
          const w = bw * 0.56;
          const top = y(d.fpts);
          return (
            <g key={d.eventId} onPointerEnter={() => setHi(i)} onPointerLeave={() => setHi(null)}>
              <rect x={pad.l + i * bw} y={pad.t} width={bw} height={H - pad.t - pad.b} fill="transparent" />
              <path
                d={`M${x0},${H - pad.b} L${x0},${top + 4} Q${x0},${top} ${x0 + 4},${top} L${x0 + w - 4},${top} Q${x0 + w},${top} ${x0 + w},${top + 4} L${x0 + w},${H - pad.b} Z`}
                fill={hi === i ? "var(--series-1)" : "color-mix(in srgb, var(--series-1) 75%, transparent)"}
              />
              <text x={x0 + w / 2} y={top - 4} textAnchor="middle" fontSize={10} fill="var(--text-2)" fontFamily="var(--font-num)">
                {d.fpts.toFixed(1)}
              </text>
              <text x={x0 + w / 2} y={H - 7} textAnchor="middle" fontSize={10} fill="var(--text-3)">
                {d.atVs === "@" ? "@" : "v"}{d.opp}
              </text>
            </g>
          );
        })}
      </svg>
      {hi !== null && (
        <div className="tooltip" style={{ left: `${((pad.l + hi * bw + bw / 2) / W) * 100}%`, top: -8, transform: "translate(-50%,-100%)" }}>
          <b>
            {data[hi].result} {data[hi].score} {data[hi].atVs} {data[hi].opp}
          </b>
          <div className="num">{data[hi].fpts.toFixed(1)} fantasy pts</div>
        </div>
      )}
    </div>
  );
}

/** Funding legs as signed bars around zero, with the cap marked. */
export function FundingBars({ legs }: { legs: { label: string; value: number; note?: string }[]; cap: number }) {
  const max = Math.max(...legs.map((l) => Math.abs(l.value)), 1e-9);
  return (
    <div className="fund-bars">
      {legs.map((l) => {
        const w = (Math.abs(l.value) / max) * 50;
        return (
          <div key={l.label} className="fund-bar-row">
            <span className="fund-label">
              {l.label}
              {l.note && <small>{l.note}</small>}
            </span>
            <span className="fund-track" aria-hidden="true">
              <span className="fund-zero" />
              <span
                className={`fund-fill ${l.value >= 0 ? "pos" : "neg"}`}
                style={{ width: `${w}%`, left: l.value >= 0 ? "50%" : `${50 - w}%` }}
              />
            </span>
            <span className={`num fund-val ${l.value > 0 ? "down" : l.value < 0 ? "up" : "dim"}`}>
              {l.value >= 0 ? "+" : "−"}
              {Math.abs(l.value * 100).toFixed(4)}%
            </span>
          </div>
        );
      })}
    </div>
  );
}
