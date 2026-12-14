// Plain maths for simple mode's trade box. No runtime imports, so Node's
// test runner can load this file directly.

export interface Sizing {
  contracts: number;
  exposure: number;
  margin: number;
  minAmount: number;
}

/** Turn a dollar amount at a leverage into whole contracts. */
export function sizeFromAmount(amount: number, leverage: number, price: number, mult: number): Sizing {
  const unit = price * mult;
  if (!(unit > 0) || !(leverage > 0)) return { contracts: 0, exposure: 0, margin: 0, minAmount: 0 };
  const raw = (Math.max(0, amount) * leverage) / unit;
  // A hair of tolerance so $93.49 at 9.349 x 10 still buys one contract.
  const contracts = Math.floor(raw + 1e-9);
  const exposure = contracts * unit;
  return { contracts, exposure, margin: exposure / leverage, minAmount: unit / leverage };
}

export interface CloseOutInput {
  equity: number;
  maintenance: number;
  mark: number;
  mult: number;
  maintRate: number;
  currentSize: number;
  newSize: number;
  fee: number;
}

/**
 * The mark at which the position, at its new size, would tip the account into
 * liquidation, holding everything else still. Same formula as the server's
 * liq_price (server/src/exchange.rs), with the trade's fee taken off equity.
 */
export function closeOutPrice(a: CloseOutInput): number | null {
  if (a.newSize === 0) return null;
  const eq = a.equity - a.fee;
  const other = a.maintenance - Math.abs(a.currentSize) * a.mark * a.mult * a.maintRate;
  const denom = a.newSize * a.mult - Math.abs(a.newSize) * a.mult * a.maintRate;
  if (denom === 0) return null;
  const px = (other - eq + a.newSize * a.mult * a.mark) / denom;
  return px > 0 && Number.isFinite(px) ? px : null;
}

/** Signed dollars the holder pays per hour (negative means they earn). */
export function hourlyFunding(size: number, mark: number, mult: number, rate: number, intervalSecs: number): number {
  if (!(intervalSecs > 0)) return 0;
  return size * mark * mult * rate * (3600 / intervalSecs);
}

/** The leverage buttons to offer, never above the market's maximum. */
export function leverageSteps(max: number): number[] {
  const steps = [1, 2, 3, 5, 10].filter((s) => s <= max);
  if (max >= 1 && !steps.includes(max)) steps.push(max);
  return steps;
}

export interface BoardStats {
  /** the average franchise, $B */
  index: number;
  /** the franchises' total value against 24 hours ago */
  indexChange: number;
  /** all franchises at mark, $B */
  leagueValue: number;
  /** all players at mark, $M */
  playerValue: number;
  players: number;
}

/** The League board's headline numbers, as Pro's dashboard computes them. */
export function boardStats(markets: { kind: "team" | "player"; mark: number; open24h: number }[]): BoardStats {
  const teams = markets.filter((m) => m.kind === "team");
  const players = markets.filter((m) => m.kind === "player");
  const value = teams.reduce((s, m) => s + m.mark, 0);
  const before = teams.reduce((s, m) => s + m.open24h, 0);
  return {
    index: teams.length ? value / teams.length : 0,
    indexChange: before > 0 ? value / before - 1 : 0,
    leagueValue: value,
    playerValue: players.reduce((s, m) => s + m.mark, 0),
    players: players.length,
  };
}

/** The College board's headline numbers: the average player's move today, their total value, how many. */
export function collegeBoardStats(players: { mark: number; open24h: number }[]): { avgChange: number; total: number; players: number } {
  const moves = players.filter((m) => m.open24h > 0).map((m) => m.mark / m.open24h - 1);
  return {
    avgChange: moves.length ? moves.reduce((s, x) => s + x, 0) / moves.length : 0,
    total: players.reduce((s, m) => s + m.mark, 0),
    players: players.length,
  };
}

/** The `n` most valuable markets, most valuable first. */
export function topPlayers<T extends { mark: number }>(markets: T[], n: number): T[] {
  return [...markets].sort((a, b) => b.mark - a.mark).slice(0, n);
}

/** How far back the chart reaches, in words for the change beside it: 7200 → "in the past 2 hours". */
export function chartSpan(seconds: number): string {
  if (!(seconds > 0)) return "so far";
  const say = (n: number, unit: string) => (n === 1 ? `in the past ${unit}` : `in the past ${n} ${unit}s`);
  if (seconds < 3600) return say(Math.max(1, Math.round(seconds / 60)), "minute");
  if (seconds < 48 * 3600) return say(Math.round(seconds / 3600), "hour");
  if (seconds < 14 * 86400) return say(Math.round(seconds / 86400), "day");
  if (seconds < 60 * 86400) return say(Math.round(seconds / (7 * 86400)), "week");
  return say(Math.round(seconds / (30 * 86400)), "month");
}

export interface ChartRange {
  label: string;
  /** what the button means, for its tooltip and screen readers */
  name: string;
  /** how far back it reaches; null for the market's whole life */
  secs: number | null;
  /** candle size asked of the server; 0 draws the past minute from live prices instead */
  tf: number;
  limit: number;
  /** finer candles to show instead while the daily ones reach no further than these do */
  fine?: { tf: number; limit: number };
}

/** The chart's ranges. The server keeps 1-minute candles for a day, hourly ones for 30 days
 *  and daily ones for 400. */
export const CHART_RANGES: ChartRange[] = [
  { label: "1m", name: "Past minute", secs: 60, tf: 0, limit: 0 },
  { label: "1h", name: "Past hour", secs: 3600, tf: 60, limit: 60 },
  { label: "1D", name: "Past day", secs: 86400, tf: 300, limit: 288 },
  { label: "1M", name: "Past month", secs: 30 * 86400, tf: 3600, limit: 720 },
  { label: "1Y", name: "Past year", secs: 365 * 86400, tf: 86400, limit: 366, fine: { tf: 3600, limit: 720 } },
  { label: "Lifetime", name: "Since it listed", secs: null, tf: 86400, limit: 400, fine: { tf: 3600, limit: 720 } },
];

/** Daily candles only beat the hourly ones once they reach back past the hours' 30 days. */
export function daysReachFurther(daily: Pt[], now: number): boolean {
  return daily.length > 0 && daily[0].time <= now - 30 * 86400;
}

const RANGE_WORDS: Record<number, string> = { 60: "minute", 3600: "hour", 86400: "day", [30 * 86400]: "month", [365 * 86400]: "year" };

/** The words beside the change: the range itself when the data covers it, else how far the data reaches. */
export function rangeLabel(secs: number | null, covered: number): string {
  if (secs !== null && RANGE_WORDS[secs] && covered >= secs * 0.9) return `in the past ${RANGE_WORDS[secs]}`;
  return chartSpan(covered);
}

export interface Pt {
  time: number;
  value: number;
}

/** The last `secs` seconds of prices, starting from the price as it stood at the cutoff.
 *  Sorted, one point per second (the latest wins). */
export function liveWindow(points: Pt[], now: number, secs: number): Pt[] {
  const bySec = new Map<number, number>();
  for (const p of [...points].sort((a, b) => a.time - b.time)) bySec.set(p.time, p.value);
  const sorted = [...bySec.entries()].sort((a, b) => a[0] - b[0]).map(([time, value]) => ({ time, value }));
  const cutoff = now - secs;
  const before = sorted.filter((p) => p.time <= cutoff).pop();
  const after = sorted.filter((p) => p.time > cutoff);
  return before ? [{ time: cutoff, value: before.value }, ...after] : after;
}

/** Probabilities as whole percents that add up to 100 (largest remainder), after scaling them to
 *  a total of one: venues' three result prices rarely add up exactly. */
export function wholePercents(probs: number[]): number[] {
  const total = probs.reduce((s, p) => s + Math.max(0, p), 0);
  if (!(total > 0)) return probs.map(() => 0);
  const exact = probs.map((p) => (Math.max(0, p) / total) * 100);
  const out = exact.map(Math.floor);
  let left = 100 - out.reduce((s, x) => s + x, 0);
  const order = exact.map((x, i) => [x - Math.floor(x), i] as const).sort((a, b) => b[0] - a[0]);
  for (const [, i] of order) {
    if (left <= 0) break;
    out[i] += 1;
    left -= 1;
  }
  return out;
}
