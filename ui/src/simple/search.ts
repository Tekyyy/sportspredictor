// Explore's search: one kind at a time, biggest first, and how many of the
// other kind would match, so "Mahomes" on the Teams tab can point to Players.

export interface Searchable {
  symbol: string;
  kind: "team" | "player";
  name: string;
  team: string;
  pos: string | null;
  delisted: boolean;
  mark: number;
  status?: string;
}

export function searchMarkets<T extends Searchable>(
  markets: T[],
  teamWords: (abbr: string) => string[],
  kind: "team" | "player",
  query: string,
): { list: T[]; other: number } {
  const q = query.trim().toLowerCase();
  const hit = (m: T) => !q || [m.name, m.symbol, m.team, m.pos ?? "", ...teamWords(m.team)].some((s) => s.toLowerCase().includes(q));
  const live = markets.filter((m) => !m.delisted && hit(m));
  return {
    list: live.filter((m) => m.kind === kind).sort((a, b) => b.mark - a.mark),
    other: live.filter((m) => m.kind !== kind).length,
  };
}

type Words = (abbr: string) => string[];

const queryHit = <T extends Searchable>(m: T, words: Words, q: string) =>
  !q || [m.name, m.symbol, m.team, m.pos ?? "", ...words(m.team)].some((s) => s.toLowerCase().includes(q));

export interface PlayerFilters {
  q: string;
  /** a position such as "QB", or "ALL" */
  pos: string;
  /** a team abbreviation, or "ALL" */
  team: string;
  /** injured or otherwise not active only */
  hurt: boolean;
  /** college: a conference such as "SEC", or "ALL" */
  conf?: string;
}

/** The Players page: every filter applied, biggest first; `other` counts teams matching the search alone.
 *  `confOf` maps a school to its conference (college). */
export function filterPlayers<T extends Searchable>(markets: T[], words: Words, f: PlayerFilters, confOf: Record<string, string> = {}): { list: T[]; other: number } {
  const q = f.q.trim().toLowerCase();
  const live = markets.filter((m) => !m.delisted && queryHit(m, words, q));
  const conf = f.conf ?? "ALL";
  return {
    list: live
      .filter((m) => m.kind === "player" && (f.pos === "ALL" || m.pos === f.pos) && (f.team === "ALL" || m.team === f.team) && (conf === "ALL" || confOf[m.team] === conf) && (!f.hurt || (m.status ?? "Active") !== "Active"))
      .sort((a, b) => b.mark - a.mark),
    other: q ? live.filter((m) => m.kind === "team").length : 0,
  };
}

export interface TeamFilters {
  q: string;
  conf: "ALL" | "AFC" | "NFC";
  /** a division name such as "AFC East", or "ALL" */
  division: string;
}

/** The Franchises page; `other` counts players matching the search alone. */
export function filterTeams<T extends Searchable>(markets: T[], words: Words, f: TeamFilters, divisions: { name: string; teams: string[] }[]): { list: T[]; other: number } {
  const q = f.q.trim().toLowerCase();
  const divisionOf = new Map(divisions.flatMap((d) => d.teams.map((t) => [t, d.name] as const)));
  const live = markets.filter((m) => !m.delisted && queryHit(m, words, q));
  return {
    list: live
      .filter((m) => {
        if (m.kind !== "team") return false;
        const div = divisionOf.get(m.symbol) ?? "";
        return (f.conf === "ALL" || div.startsWith(f.conf)) && (f.division === "ALL" || div === f.division);
      })
      .sort((a, b) => b.mark - a.mark),
    other: q ? live.filter((m) => m.kind === "player").length : 0,
  };
}

/** One league's open markets (markets from before leagues existed are pro). */
export function marketsOf<T extends { league?: "pro" | "college" | "spain"; delisted: boolean }>(markets: T[], league: "pro" | "college" | "spain"): T[] {
  return markets.filter((m) => (m.league ?? "pro") === league && !m.delisted);
}
