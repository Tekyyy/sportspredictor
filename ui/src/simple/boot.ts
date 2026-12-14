// Imported first by main.tsx, before any module reads the address: a Pro link
// opened in simple mode (or the reverse) is moved to the matching page, and an
// address without a page opens the league picked last.
import { readLeague, readMode } from "./mode";
import { hashForMode, leagueFromHash, proHref, simpleHref } from "./route";

const mode = readMode();
const bare = leagueFromHash(location.hash) === null && !/^#\/?(join|signin)(\/|$)/.test(location.hash);
const last = readLeague();
const fixed = bare && last !== "pro" ? (mode === "simple" ? simpleHref("dashboard", null, undefined, last) : proHref("dashboard", null, last)) : hashForMode(mode, location.hash);
if (fixed) history.replaceState(null, "", fixed);
