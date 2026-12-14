// A game's prediction-market lines in plain words. Pure, so the tests can run it.
import type { Venue } from "../api/types";

/** A point-spread line: "Texans win by 7 or more" (line −6.5) or "Colts lose by 3 or fewer, or win" (+3.5). */
export function spreadText(team: string, line: number): string {
  if (line < 0) return `${team} win by ${Math.ceil(-line)} or more`;
  return `${team} lose by ${Math.floor(line)} or fewer, or win`;
}

/** A total line: 44.5 → "45 or more points in total"; in soccer 2.5 → "3 or more goals in total". */
export function totalText(line: number, unit: "points" | "goals" = "points"): string {
  return `${Math.ceil(line)} or more ${unit} in total`;
}

/** Volume as each venue counts it: dollars on Polymarket, $1 contracts on Kalshi. */
export function venueVolume(venue: Venue, n: number | null, money: (n: number) => string): string {
  if (n === null) return "—";
  return venue === "kalshi" ? `${money(n).replace("$", "")} contracts` : money(n);
}

/** Whole percents for the two sides that add up to 100, led by the home side; the venues' own
 *  prices can sum to 101 (0.16 + 0.85). Either side alone is enough; null when neither has a price. */
export function winSplit(away: number | null, home: number | null): { away: number | null; home: number | null } {
  const base = home ?? (away === null ? null : 1 - away);
  if (base === null) return { away: null, home: null };
  const h = Math.round(base * 100);
  return { away: 100 - h, home: h };
}
