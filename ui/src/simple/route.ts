// Hash routes for both views and every league, and the mapping between them.
//   simple: #/s/<page>[/<arg>]         other leagues: #/s/<league>/<page>[/<arg>]
//   Pro:    #/<page>[/<arg>]           other leagues: #/<league>/<page>[/<arg>]
// The seven pages match one to one; college has no Franchises page (it lands on the dashboard).
// La Liga keeps it: there it lists the clubs.
// No imports: the tests run this file directly.

export type SimplePage = "dashboard" | "trade" | "portfolio" | "games" | "players" | "franchises" | "leaders";
export type League = "pro" | "college" | "spain";
export const LEAGUES: League[] = ["pro", "college", "spain"];
/** Pro and college football by their sport, never the pro league's own name; La Liga by its name. */
export const LEAGUE_NAME: Record<League, string> = { pro: "Pro football", college: "College football", spain: "La Liga" };
export const LEAGUE_SHORT: Record<League, string> = { pro: "Pro", college: "College", spain: "La Liga" };
/** The leagues that live under their own prefix (pro has none). */
const PREFIXED: League[] = ["college", "spain"];
const prefixed = (seg: string | undefined): League | null => ((PREFIXED as string[]).includes(seg ?? "") ? (seg as League) : null);

export interface SimpleRoute {
  page: SimplePage;
  /** the market symbol on the trade page (upper-cased), or the game id on a game page */
  arg: string | null;
  league: League;
}

const PAGES: SimplePage[] = ["dashboard", "trade", "portfolio", "games", "players", "franchises", "leaders"];
const ALIASES: Record<string, SimplePage> = { home: "dashboard", explore: "franchises", m: "trade", market: "trade" };

const toPage = (seg: string): SimplePage | null => ((PAGES as string[]).includes(seg) ? (seg as SimplePage) : ALIASES[seg] ?? null);
const symbol = (arg: string | undefined): string | null => (arg ? decodeURIComponent(arg).toUpperCase() : null);
const gameId = (arg: string | undefined): string | null => (arg ? decodeURIComponent(arg) : null);
/** The page's own argument: a market on the trade page, a game on the games page, nothing elsewhere. */
const argOf = (page: SimplePage, arg: string | undefined): string | null => (page === "trade" ? symbol(arg) : page === "games" ? gameId(arg) : null);
/** College has no franchise pages. */
const fit = (page: SimplePage, league: League): SimplePage => (league === "college" && page === "franchises" ? "dashboard" : page);

// ---------------------------------------------------------------------------
// the league being viewed: links built without one point into it
// ---------------------------------------------------------------------------

let current: League = "pro";
export function currentLeague(): League {
  return current;
}
export function setCurrentLeague(league: League): void {
  current = league;
}

/** The league a page address is in, or null when the hash isn't a page (empty, sign-in links). */
export function leagueFromHash(hash: string): League | null {
  const path = hash.split("?")[0];
  const m = /^#\/?(?:s\/)?(college|spain)(\/|$)/.exec(path);
  if (m) return m[1] as League;
  if (path.startsWith("#/s")) return "pro";
  const seg = path.replace(/^#\/?/, "").split("/")[0];
  return (PAGES as string[]).includes(seg) ? "pro" : null;
}

// ---------------------------------------------------------------------------
// simple view
// ---------------------------------------------------------------------------

export function parseSimpleHash(hash: string): SimpleRoute | null {
  if (!hash.startsWith("#/s/") && hash !== "#/s") return null;
  let segs = hash.slice(4).split("?")[0].split("/");
  const league: League = prefixed(segs[0]) ?? "pro";
  if (league !== "pro") segs = segs.slice(1);
  const [seg = "", arg] = segs;
  const page = fit(toPage(seg) ?? "dashboard", league);
  return { page, arg: argOf(page, arg), league };
}

export function simpleHref(page: SimplePage, arg?: string | null, params?: Record<string, string>, league: League = current): string {
  const root = league === "pro" ? "#/s" : `#/s/${league}`;
  const base = (page === "trade" || page === "games") && arg ? `${root}/${page}/${encodeURIComponent(arg)}` : `${root}/${page}`;
  const q = new URLSearchParams(Object.entries(params ?? {}).filter(([, v]) => v !== "")).toString();
  return q ? `${base}?${q}` : base;
}

/** A list page's filters, kept in its address so Back brings them back: #/s/players?q=…&pos=… */
export function simpleQuery(hash: string): Record<string, string> {
  const i = hash.indexOf("?");
  return i < 0 ? {} : Object.fromEntries(new URLSearchParams(hash.slice(i + 1)));
}

// ---------------------------------------------------------------------------
// Pro view
// ---------------------------------------------------------------------------

export interface ProRoute {
  page: SimplePage;
  arg: string | null;
  league: League;
}

export function parseProHash(hash: string): ProRoute {
  let parts = hash.split("?")[0].replace(/^#\/?/, "").split("/").filter(Boolean);
  const league: League = prefixed(parts[0]) ?? "pro";
  if (league !== "pro") parts = parts.slice(1);
  const page = fit((PAGES as string[]).includes(parts[0] ?? "") ? (parts[0] as SimplePage) : "dashboard", league);
  return { page, arg: parts[1] ? decodeURIComponent(parts[1]).toUpperCase() : null, league };
}

export function proHref(page: SimplePage, arg?: string | null, league: League = current): string {
  const root = league === "pro" ? "#" : `#/${league}`;
  return arg ? `${root}/${page}/${encodeURIComponent(arg)}` : `${root}/${page}`;
}

// ---------------------------------------------------------------------------
// between the views
// ---------------------------------------------------------------------------

/** Where a Pro hash lands in simple mode. */
export function toSimpleHash(proHash: string): string {
  let parts = proHash.split("?")[0].replace(/^#\/?/, "").split("/");
  const league: League = prefixed(parts[0]) ?? "pro";
  if (league !== "pro") parts = parts.slice(1);
  const [seg = "", arg] = parts;
  const page = fit((PAGES as string[]).includes(seg) ? (seg as SimplePage) : "dashboard", league);
  return simpleHref(page, argOf(page, arg), undefined, league);
}

/** Where a simple hash lands in Pro. */
export function toProHash(simpleHash: string): string {
  const r = parseSimpleHash(simpleHash) ?? { page: "dashboard" as SimplePage, arg: null, league: "pro" as League };
  return proHref(r.page, r.page === "trade" || r.page === "games" ? r.arg : null, r.league);
}

export type Mode = "simple" | "pro";

/** The hash this mode should show instead, or null when it already fits.
 *  The old #/join and #/signin links are left for the app to open the right form. */
export function hashForMode(mode: Mode, hash: string): string | null {
  if (/^#\/?(join|signin)(\/|$)/.test(hash)) return null;
  const isSimple = parseSimpleHash(hash) !== null;
  if (mode === "simple" && !isSimple) return toSimpleHash(hash);
  if (mode === "pro" && isSimple) return toProHash(hash);
  return null;
}

/** A link to one market's trade page, in that market's own league. */
export function tradeHref(symbol: string, league: League | undefined): string {
  return simpleHref("trade", symbol, undefined, league ?? "pro");
}

/** The market the trade page opens on: your biggest holding, else the Chiefs. */
export function defaultMarket(positions: { market: string; notional: string }[]): string {
  let best: string | null = null;
  let size = -1;
  for (const p of positions) {
    const n = Math.abs(parseFloat(p.notional) || 0);
    if (n > size) {
      size = n;
      best = p.market;
    }
  }
  return best ?? "KC";
}

/** On #/s/trade with no market: the address to settle on once, or null while the account is still loading. */
export function settleTrade(signedIn: boolean, positions: { market: string; notional: string }[] | null): string | null {
  if (signedIn && positions === null) return null;
  return simpleHref("trade", defaultMarket(positions ?? []), undefined, "pro");
}

/** The same, per league: college and Spain open on your biggest holding there, else the most
 *  valuable market (in Spain a club: clubs are priced in $B, players in $M); null while the
 *  account or the markets are still loading. */
export function settleTradeIn(
  league: League,
  signedIn: boolean,
  positions: { market: string; notional: string }[] | null,
  markets: { symbol: string; league?: League; kind?: "team" | "player"; delisted: boolean; mark: number }[],
): string | null {
  if (league === "pro") return settleTrade(signedIn, positions);
  if (signedIn && positions === null) return null;
  const open = markets.filter((m) => m.league === league && !m.delisted);
  const ids = new Set(open.map((m) => m.symbol));
  const held = (positions ?? []).filter((p) => ids.has(p.market));
  if (held.length) return simpleHref("trade", defaultMarket(held), undefined, league);
  const clubs = open.filter((m) => m.kind === "team");
  const pool = clubs.length ? clubs : open;
  const top = pool.reduce<(typeof pool)[number] | null>((best, m) => (!best || m.mark > best.mark ? m : best), null);
  return top ? simpleHref("trade", top.symbol, undefined, league) : null;
}

/** The API's league parameter: "?league=college", "?league=spain", nothing for pro. */
export function leagueParam(league: League, join: "?" | "&" = "?"): string {
  return league === "pro" ? "" : `${join}league=${league}`;
}
