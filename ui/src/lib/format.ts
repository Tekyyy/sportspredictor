import type { MarketSummary } from "../api/types";

export const num = (v: string | number | null | undefined): number => {
  if (v === null || v === undefined) return 0;
  const n = typeof v === "number" ? v : parseFloat(v);
  return Number.isFinite(n) ? n : 0;
};

const usd0 = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 0 });
const usd2 = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", minimumFractionDigits: 2, maximumFractionDigits: 2 });

export function usd(v: string | number, dp: 0 | 2 = 2): string {
  return (dp === 0 ? usd0 : usd2).format(num(v));
}

export function signedUsd(v: string | number): string {
  const n = num(v);
  return `${n > 0 ? "+" : n < 0 ? "−" : ""}${usd2.format(Math.abs(n))}`;
}

/** $1.2M, $830K, $12.4B */
export function compactUsd(v: string | number): string {
  const n = num(v);
  const a = Math.abs(n);
  const s = n < 0 ? "−" : "";
  if (a >= 1e9) return `${s}$${(a / 1e9).toFixed(2)}B`;
  if (a >= 1e6) return `${s}$${(a / 1e6).toFixed(2)}M`;
  if (a >= 1e3) return `${s}$${(a / 1e3).toFixed(1)}K`;
  return `${s}$${a.toFixed(0)}`;
}

export function pct(v: number, dp = 2, signed = true): string {
  const shown = Math.abs(v * 100).toFixed(dp);
  const zero = parseFloat(shown) === 0;
  const s = zero ? "" : signed && v > 0 ? "+" : v < 0 ? "−" : "";
  return `${s}${shown}%`;
}

function rgb(hex: string | undefined): [number, number, number] | null {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex ?? "");
  if (!m) return null;
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
function luminance(c: [number, number, number]): number {
  const [r, g, b] = c.map((x) => {
    const s = x / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a: [number, number, number], b: [number, number, number]): number {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}
function saturation([r, g, b]: [number, number, number]): number {
  const mx = Math.max(r, g, b) / 255;
  const mn = Math.min(r, g, b) / 255;
  return mx === 0 ? 0 : (mx - mn) / mx;
}

/** Ink for a team badge: the team's alternate colour when it is a real
 *  accent (gold on red for KC, gold on green for GB), else white or black. */
export function badgeInk(primary: string | undefined, alt: string | undefined): string {
  const bg = rgb(primary);
  if (!bg) return "var(--text-1)";
  const a = rgb(alt);
  // only bright accents (gold, yellow) read well as text on a team colour
  if (a && saturation(a) > 0.45 && luminance(a) > 0.3 && contrast(a, bg) >= 2.5) return `#${alt!.replace("#", "")}`;
  return contrast([255, 255, 255], bg) >= contrast([11, 15, 20], bg) ? "#ffffff" : "#0b0f14";
}

/** A team colour that stays visible on the current surface: very dark
 *  primaries (navy, black) fall back to the team's alternate colour. */
export function visibleTeamColor(primary: string | undefined, alt: string | undefined, fallback: string): string {
  const lum = (hex: string | undefined) => {
    const m = /^#?([0-9a-f]{6})$/i.exec(hex ?? "");
    if (!m) return -1;
    const n = parseInt(m[1], 16);
    const c = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((x) => {
      const s = x / 255;
      return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  };
  const dark = document.documentElement.dataset.theme !== "light";
  const ok = (h: string | undefined) => {
    const l = lum(h);
    return l >= 0 && (dark ? l > 0.06 : l < 0.6);
  };
  if (ok(primary)) return primary!;
  if (ok(alt)) return alt!;
  return fallback;
}

/** funding rates are tiny — show 4 dp */
export function rate(v: number): string {
  return pct(v, 4);
}

export function annualized(r: number, intervalSecs: number): number {
  return r * ((365 * 86400) / intervalSecs);
}

/** Market price in its unit: franchises $B, players $M. */
export function price(v: string | number | null | undefined, dp: number): string {
  if (v === null || v === undefined) return "—";
  return num(v).toLocaleString("en-US", { minimumFractionDigits: dp, maximumFractionDigits: dp });
}

export function unit(m: Pick<MarketSummary, "kind">): string {
  return m.kind === "team" ? "B" : "M";
}

/** "$16.94B" / "$151.20M" — a market's price read as a valuation */
/** A player's two initials, with Jr/Sr/II/III/IV dropped: "Marcellous Hawkins Jr." → "MH". */
export function initialsOf(name: string): string {
  return name
    .replace(/\s+(Jr|Sr|II|III|IV)\.?$/i, "")
    .split(/\s+/)
    .filter(Boolean)
    .map((w) => w[0])
    .slice(0, 2)
    .join("")
    .toUpperCase();
}

export function valuation(m: Pick<MarketSummary, "kind" | "priceDp">, v: number): string {
  if (m.kind === "team") return `$${price(v, 2)}${unit(m)}`;
  // college players trade in $0.001M steps (priceDp 3): show them on a cheap price
  const dp = m.priceDp >= 3 ? (v < 1 ? 3 : 2) : 1;
  return `$${price(v, dp)}${unit(m)}`;
}

export function qty(v: string | number): string {
  return num(v).toLocaleString("en-US", { maximumFractionDigits: 0 });
}

export function timeAgo(ts: number): string {
  const s = Math.max(0, Math.floor(Date.now() / 1000 - ts));
  if (s < 60) return `${s}s ago`;
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return `${Math.floor(s / 86400)}d ago`;
}

export function countdown(ts: number): string {
  const s = Math.max(0, Math.floor(ts - Date.now() / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  if (h > 24) return `${Math.floor(h / 24)}d ${h % 24}h`;
  if (h > 0) return `${h}h ${String(m).padStart(2, "0")}m`;
  return `${m}:${String(sec).padStart(2, "0")}`;
}

export function clock(ts: number): string {
  return new Date(ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

export function kickoff(ts: number): string {
  return new Date(ts * 1000).toLocaleString([], { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

export function dayLabel(ts: number): string {
  return new Date(ts * 1000).toLocaleDateString([], { weekday: "long", month: "long", day: "numeric" });
}

export function tone(v: number): "up" | "down" | "flat" {
  return v > 0 ? "up" : v < 0 ? "down" : "flat";
}

export function intervalLabel(secs: number): string {
  return secs >= 3600 ? `${secs / 3600}h` : `${secs / 60}m`;
}

/** 1st, 2nd, 3rd, 4th … 11th, 12th, 13th … 21st, 22nd */
export function ordinal(n: number): string {
  const teen = n % 100 >= 11 && n % 100 <= 13;
  const suffix = teen ? "th" : (["th", "st", "nd", "rd"][n % 10] ?? "th");
  return `${n}${suffix}`;
}
