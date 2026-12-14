// Which interface shows (simple or Pro), remembered per browser.
// No React and no atoms here: boot.ts runs this before the app's modules load.
import type { League, Mode } from "./route";

export const MODE_KEY = "franchise.mode";

export function readMode(): Mode {
  try {
    const m = localStorage.getItem(MODE_KEY);
    if (m === "simple" || m === "pro") return m;
  } catch {
    /* storage blocked: fall back to the default */
  }
  return "simple";
}

export const LEAGUE_KEY = "franchise.league";

/** The last league picked in the sidebar (pro until one is). */
export function readLeague(): League {
  try {
    const l = localStorage.getItem(LEAGUE_KEY);
    return l === "college" || l === "spain" ? l : "pro";
  } catch {
    return "pro";
  }
}

export function saveLeague(league: League): void {
  try {
    localStorage.setItem(LEAGUE_KEY, league);
  } catch {
    /* the choice just won't persist */
  }
}

export function saveMode(mode: Mode): void {
  try {
    localStorage.setItem(MODE_KEY, mode);
  } catch {
    /* the choice just won't persist */
  }
}

/** Replace the address's hash without a new history entry, and tell the routers. */
export function setHash(hash: string): void {
  if (location.hash === hash) return;
  history.replaceState(null, "", hash);
  window.dispatchEvent(new HashChangeEvent("hashchange"));
}
