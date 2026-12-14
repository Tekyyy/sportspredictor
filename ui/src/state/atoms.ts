import { atom } from "jotai";
import { loadToken } from "../api/client";
import type { BookView, FeedMeta, FlowEvent, LiqEvent, MarketSummary, Me, TeamInfo, Standing, Game } from "../api/types";
import { readLeague, readMode } from "../simple/mode";
import { leagueFromHash, parseProHash, proHref, setCurrentLeague, type League, type Mode } from "../simple/route";
import { marketsOf } from "../simple/search";

/** Which interface shows: the simple view (default) or the Pro trading view. */
export const modeAtom = atom<Mode>(readMode());

export const tokenAtom = atom<string | null>(loadToken());
export const meAtom = atom<Me | null>(null);

export const marketsAtom = atom<MarketSummary[]>([]);
export const marketMapAtom = atom((get) => new Map(get(marketsAtom).map((m) => [m.symbol, m])));
export const marketsMetaAtom = atom<{ ts: number; insurance: string; feed: FeedMeta | null; liquidations: LiqEvent[] }>({
  ts: 0,
  insurance: "0",
  feed: null,
  liquidations: [],
});

/** the market the websocket streams a live book for */
export const subscriptionAtom = atom<string | null>(null);
export const bookAtom = atom<BookView | null>(null);
/** the market whose advanced stats panel is open (a player or a franchise), or null */
export const advancedStatsAtom = atom<string | null>(null);
/** the franchise a player's stats were opened from (its roster), for the way back */
export const statsBackAtom = atom<string | null>(null);
/** the subscribed market's live order flow, newest first (capped) */
export const flowAtom = atom<FlowEvent[]>([]);
/** events per second over the last few seconds, for the book's header */
export const flowRateAtom = atom<number>(0);

export const connectionAtom = atom<"connecting" | "live" | "offline">("connecting");

export interface TeamRow {
  team: TeamInfo;
  record: string | null;
  standing: Standing | null;
  nextGame: Game | null;
  /** college schools: SEC, Big Ten, Big 12, ACC or Notre Dame */
  conference?: string | null;
  /** Spanish clubs: points in the table (the place is standing.seed) */
  points?: number | null;
  /** the team's own market (a club's may be CODE-CF when another league holds its code) */
  symbol?: string | null;
}
export const teamsAtom = atom<Record<string, TeamRow>>({});
/** the 68 college schools, by school code */
export const collegeTeamsAtom = atom<Record<string, TeamRow>>({});
/** the Spanish clubs, by club code */
export const spainTeamsAtom = atom<Record<string, TeamRow>>({});
/** every league's teams: a team code means a different team in each ("MIA", "ALA") */
export const allTeamsAtom = atom((get) => ({ pro: get(teamsAtom), college: get(collegeTeamsAtom), spain: get(spainTeamsAtom) }) as Record<League, Record<string, TeamRow>>);

/** The league on screen: the address says, else the last one picked. Kept in step by useLeagueSync. */
const initialLeague: League = (typeof location !== "undefined" ? leagueFromHash(location.hash) : null) ?? readLeague();
setCurrentLeague(initialLeague);
export const leagueAtom = atom<League>(initialLeague);
/** The open markets of the league on screen. */
export const leagueMarketsAtom = atom((get) => marketsOf(get(marketsAtom), get(leagueAtom)));
/** The teams of the league on screen: pro franchises, the 68 schools, or the Spanish clubs. */
export const leagueTeamsAtom = atom((get) => get(allTeamsAtom)[get(leagueAtom)]);
export const sparklinesAtom = atom<Record<string, number[]>>({});

/** "waitlist" is the way in while accounts are by invitation; sign-in stays reachable at #/signin. */
export type AuthMode = "login" | "register" | "waitlist";
export const authModalAtom = atom<AuthMode | null>(null);
export const adminOpenAtom = atom(false);

export interface Toast {
  id: number;
  title: string;
  body?: string;
  tone?: "up" | "down" | "info";
}
export const toastsAtom = atom<Toast[]>([]);

/** Show real team logos and player photos (off by default: teams render as
 *  colour badges with their abbreviation, players as initials). */
function initialPhotos(): boolean {
  try {
    return localStorage.getItem("gridiron.photos") === "1";
  } catch {
    return false;
  }
}
export const photosAtom = atom<boolean>(initialPhotos());

export type Theme = "dark" | "light";
function initialTheme(): Theme {
  try {
    const t = localStorage.getItem("gridiron.theme");
    if (t === "light" || t === "dark") return t;
  } catch {
    /* ignore */
  }
  return "dark";
}
export const themeAtom = atom<Theme>(initialTheme());

// ---------------------------------------------------------------------------
// routing: #/page/arg, or #/college/page/arg (college has no franchises page)
// ---------------------------------------------------------------------------
export type Page = "dashboard" | "trade" | "portfolio" | "games" | "players" | "franchises" | "leaders";
export interface Route {
  page: Page;
  arg: string | null;
  league: League;
}

export function parseHash(hash: string): Route {
  return parseProHash(hash);
}

/** A Pro link; without a league it stays in the one on screen. */
export function href(page: Page, arg?: string | null, league?: League): string {
  return proHref(page, arg, league);
}

export const routeAtom = atom<Route>(parseHash(typeof location !== "undefined" ? location.hash : ""));
