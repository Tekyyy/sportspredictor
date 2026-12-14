import { test } from "node:test";
import { equal, deepEqual, ok } from "node:assert/strict";
import { sizeFromAmount, closeOutPrice, hourlyFunding, leverageSteps, boardStats } from "../src/simple/calc.ts";
import { parseSimpleHash, toSimpleHash, toProHash, hashForMode, defaultMarket } from "../src/simple/route.ts";

const closeTo = (a: number, b: number) => ok(Math.abs(a - b) < 1e-4, `${a} is not close to ${b}`);

test("sizeFromAmount 1x", () => { const r = sizeFromAmount(1000, 1, 9.349, 100); equal(r.contracts, 1); closeTo(r.exposure, 934.9); closeTo(r.margin, 934.9); closeTo(r.minAmount, 934.9); });
test("sizeFromAmount 5x", () => { const r = sizeFromAmount(1000, 5, 9.349, 100); equal(r.contracts, 5); closeTo(r.exposure, 4674.5); closeTo(r.margin, 934.9); });
test("sizeFromAmount below one contract", () => { const r = sizeFromAmount(500, 1, 9.349, 100); equal(r.contracts, 0); closeTo(r.minAmount, 934.9); });

const acct = { equity: 100000, maintenance: 0, mark: 9.349, mult: 100, maintRate: 0.05, currentSize: 0, fee: 0 };
test("closeOutPrice long", () => closeTo(closeOutPrice({ ...acct, newSize: 1000 })!, 8.78842));
test("closeOutPrice short", () => closeTo(closeOutPrice({ ...acct, newSize: -1000 })!, 9.85619));
test("closeOutPrice none when safe", () => equal(closeOutPrice({ ...acct, newSize: 5 }), null));

test("hourlyFunding long pays", () => closeTo(hourlyFunding(5, 9.349, 100, 0.0001, 3600), 0.46745));
test("hourlyFunding short earns", () => closeTo(hourlyFunding(-5, 9.349, 100, 0.0001, 3600), -0.46745));

test("leverageSteps", () => {
  deepEqual(leverageSteps(10), [1, 2, 3, 5, 10]);
  deepEqual(leverageSteps(5), [1, 2, 3, 5]);
  deepEqual(leverageSteps(2), [1, 2]);
  deepEqual(leverageSteps(4), [1, 2, 3, 4]);
});

test("parseSimpleHash", () => {
  deepEqual(parseSimpleHash("#/s/trade/kc"), { page: "trade", arg: "KC", league: "pro" });
  deepEqual(parseSimpleHash("#/s/trade"), { page: "trade", arg: null, league: "pro" });
  deepEqual(parseSimpleHash("#/s/m/kc"), { page: "trade", arg: "KC", league: "pro" });
  deepEqual(parseSimpleHash("#/s/home"), { page: "dashboard", arg: null, league: "pro" });
  deepEqual(parseSimpleHash("#/s/explore"), { page: "franchises", arg: null, league: "pro" });
  deepEqual(parseSimpleHash("#/s/players"), { page: "players", arg: null, league: "pro" });
  deepEqual(parseSimpleHash("#/s/nope"), { page: "dashboard", arg: null, league: "pro" });
  equal(parseSimpleHash("#/trade/KC"), null);
});

test("mode mapping", () => {
  for (const p of ["dashboard", "portfolio", "games", "players", "franchises", "leaders"]) {
    equal(toSimpleHash(`#/${p}`), `#/s/${p}`);
    equal(toProHash(`#/s/${p}`), `#/${p}`);
  }
  equal(toSimpleHash("#/trade/KC"), "#/s/trade/KC"); equal(toProHash("#/s/trade/KC"), "#/trade/KC");
  equal(toSimpleHash("#/trade"), "#/s/trade"); equal(toProHash("#/s/trade"), "#/trade");
  equal(toSimpleHash("#/games/401"), "#/s/games/401");equal(toSimpleHash(""), "#/s/dashboard"); equal(toSimpleHash("#/nope"), "#/s/dashboard");
  equal(toProHash("#/s/m/KC"), "#/trade/KC"); equal(toProHash("#/s/home"), "#/dashboard"); equal(toProHash("#/s/explore"), "#/franchises");
});

test("hashForMode", () => {
  equal(hashForMode("simple", "#/trade/KC"), "#/s/trade/KC");
  equal(hashForMode("simple", "#/s/games"), null);
  equal(hashForMode("simple", ""), "#/s/dashboard");
  equal(hashForMode("pro", "#/s/trade/KC"), "#/trade/KC");
  equal(hashForMode("pro", "#/portfolio"), null);
  equal(hashForMode("pro", ""), null);
  equal(hashForMode("simple", "#/join"), null);
  equal(hashForMode("pro", "#/signin"), null);
});

test("defaultMarket", () => {
  equal(defaultMarket([]), "KC");
  equal(defaultMarket([{ market: "BUF", notional: "-900" }, { market: "KC", notional: "500" }]), "BUF");
});

import { closeResult, orderResult } from "../src/simple/results.ts";

test("closeResult nothing filled", () => {
  const r = closeResult({ status: "cancelled", filled: "0" }, 50, "Chiefs", "$9.34B");
  ok(r.title.startsWith("Couldn't close Chiefs"), r.title);
  equal(r.tone, "down");
});
test("closeResult partial", () => equal(closeResult({ status: "partial", filled: "20" }, 50, "Chiefs", "$9.34B").title, "Closed 20 of 50 contracts of Chiefs"));
test("closeResult full", () => equal(closeResult({ status: "filled", filled: "50" }, 50, "Chiefs", "$9.34B").title, "Closed Chiefs"));

const base = { type: "market" as const, name: "Chiefs", limitText: "$9.00B" };
test("orderResult new position", () => equal(orderResult({ status: "filled", filled: "1", remaining: "0" }, { ...base, dir: "up", requested: 1, current: 0 }).title, "You're in: long 1 contract of Chiefs"));
test("orderResult partial market fill", () => {
  const r = orderResult({ status: "partial", filled: "20", remaining: "0" }, { ...base, dir: "up", requested: 50, current: 0 });
  equal(r.body, "The other 30 couldn't fill near the current price.");
});
test("orderResult partial limit fill", () => {
  const r = orderResult({ status: "partial", filled: "2", remaining: "3" }, { ...base, type: "limit", dir: "up", requested: 5, current: 0 });
  equal(r.body, "3 more wait at your price.");
});
test("orderResult reduces a position", () => equal(orderResult({ status: "filled", filled: "2", remaining: "0" }, { ...base, dir: "down", requested: 2, current: 6 }).title, "Reduced Chiefs to 4 contracts, still long"));
test("orderResult closes a position", () => equal(orderResult({ status: "filled", filled: "6", remaining: "0" }, { ...base, dir: "down", requested: 6, current: 6 }).title, "Closed Chiefs"));
test("orderResult flips a position", () => equal(orderResult({ status: "filled", filled: "8", remaining: "0" }, { ...base, dir: "down", requested: 8, current: 6 }).title, "You're in: short 2 contracts of Chiefs"));
test("orderResult resting", () => equal(orderResult({ status: "resting", filled: "0", remaining: "5" }, { ...base, type: "limit", dir: "up", requested: 5, current: 0 }).title, "Order placed at $9.00B"));
test("orderResult nothing filled", () => ok(orderResult({ status: "cancelled", filled: "0", remaining: "0" }, { ...base, dir: "up", requested: 5, current: 0 }).title.startsWith("Nothing filled")));

import { searchMarkets } from "../src/simple/search.ts";

const mk = (symbol: string, kind: "team" | "player", name: string, team: string, mark: number, delisted = false) => ({ symbol, kind, name, team, pos: kind === "player" ? "QB" : null, delisted, mark });
const ms = [mk("KC", "team", "Kansas City Chiefs", "KC", 9.3), mk("MAHOMES", "player", "Patrick Mahomes", "KC", 152), mk("BUF", "team", "Buffalo Bills", "BUF", 8), mk("OLD", "player", "Old Player", "BUF", 5, true)];
const words = (abbr: string) => (abbr === "KC" ? ["Kansas City Chiefs", "Chiefs", "Kansas City"] : ["Buffalo Bills", "Bills", "Buffalo"]);
test("search counts players from the Teams tab", () => { const r = searchMarkets(ms, words, "team", "mahomes"); equal(r.list.length, 0); equal(r.other, 1); });
test("search sorts by value", () => deepEqual(searchMarkets(ms, words, "team", "").list.map((m) => m.symbol), ["KC", "BUF"]));
test("search matches a player's team nickname", () => deepEqual(searchMarkets(ms, words, "player", "chiefs").list.map((m) => m.symbol), ["MAHOMES"]));
test("search hides removed markets", () => { const r = searchMarkets(ms, words, "player", "old"); equal(r.list.length, 0); equal(r.other, 0); });

test("boardStats", () => {
  const r = boardStats([{ kind: "team", mark: 10, open24h: 9.9 }, { kind: "team", mark: 8, open24h: 8.1 }, { kind: "player", mark: 100, open24h: 90 }]);
  closeTo(r.index, 9); closeTo(r.indexChange, 0); closeTo(r.leagueValue, 18); closeTo(r.playerValue, 100); equal(r.players, 1);
  const e = boardStats([]);
  equal(e.index, 0); equal(e.indexChange, 0);
});

import { activity } from "../src/simple/activity.ts";

test("activity reads fills and holding costs newest first", () => {
  const rows = activity(
    [
      { ts: 100, market: "KC", side: "buy", price: "9.35", qty: "5", fee: "2.3", realized: "0", role: "taker" },
      { ts: 300, market: "KC", side: "sell", price: "9.40", qty: "1", fee: "1", realized: "10.5", role: "taker" },
    ],
    [
      { ts: 200, market: "KC", rate: 0.0001, size: "5", amount: "0.42" },
      { ts: 250, market: "MAHOMES", rate: -0.0001, size: "-3", amount: "-0.10" },
    ],
    (s) => (s === "KC" ? "Chiefs" : "Mahomes"),
    (_s, p) => "$" + p + "B",
  );
  deepEqual(rows.map((r) => r.text), ["Sold 1 contract of Chiefs at $9.40B", "Earned $0.10 for holding Mahomes", "Paid $0.42 to hold Chiefs", "Bought 5 contracts of Chiefs at $9.35B"]);
  deepEqual(rows.map((r) => r.amount), [10.5, 0.1, -0.42, null]);
  equal(activity([], [], (s) => s, (_s, p) => p).length, 0);
});

import { filterPlayers, filterTeams } from "../src/simple/search.ts";

const book = [
  { symbol: "MAHOMES", kind: "player" as const, name: "Patrick Mahomes", team: "KC", pos: "QB", delisted: false, mark: 152, status: "Active" },
  { symbol: "KELCE", kind: "player" as const, name: "Travis Kelce", team: "KC", pos: "TE", delisted: false, mark: 40, status: "Questionable" },
  { symbol: "ALLEN", kind: "player" as const, name: "Josh Allen", team: "BUF", pos: "QB", delisted: false, mark: 160, status: "Active" },
  { symbol: "KC", kind: "team" as const, name: "Kansas City Chiefs", team: "KC", pos: null, delisted: false, mark: 9.3, status: "Active" },
  { symbol: "BUF", kind: "team" as const, name: "Buffalo Bills", team: "BUF", pos: null, delisted: false, mark: 8, status: "Active" },
];
const allP = { q: "", pos: "ALL", team: "ALL", hurt: false };
const syms = (r: { list: { symbol: string }[] }) => r.list.map((m) => m.symbol);
test("filterPlayers by position", () => deepEqual(syms(filterPlayers(book, words, { ...allP, pos: "QB" })), ["ALLEN", "MAHOMES"]));
test("filterPlayers by team", () => deepEqual(syms(filterPlayers(book, words, { ...allP, team: "KC" })), ["MAHOMES", "KELCE"]));
test("filterPlayers injured only", () => deepEqual(syms(filterPlayers(book, words, { ...allP, hurt: true })), ["KELCE"]));
test("filterPlayers counts matching teams", () => { const r = filterPlayers(book, words, { ...allP, q: "bills" }); deepEqual(syms(r), ["ALLEN"]); equal(r.other, 1); });
const divs = [{ name: "AFC East", teams: ["BUF"] }, { name: "AFC West", teams: ["KC"] }, { name: "NFC West", teams: ["SF"] }];
const allT = { q: "", conf: "ALL" as const, division: "ALL" };
test("filterTeams by conference", () => { deepEqual(syms(filterTeams(book, words, { ...allT, conf: "AFC" }, divs)), ["KC", "BUF"]); deepEqual(syms(filterTeams(book, words, { ...allT, conf: "NFC" }, divs)), []); });
test("filterTeams by division", () => deepEqual(syms(filterTeams(book, words, { ...allT, division: "AFC East" }, divs)), ["BUF"]));
test("filterTeams counts matching players", () => { const r = filterTeams(book, words, { ...allT, q: "mahomes" }, divs); equal(r.list.length, 0); equal(r.other, 1); });

import { settleTrade, simpleQuery, simpleHref } from "../src/simple/route.ts";

test("settleTrade picks once, after the account loads", () => {
  equal(settleTrade(false, null), "#/s/trade/KC");
  equal(settleTrade(true, null), null);
  equal(settleTrade(true, [{ market: "BUF", notional: "-900" }, { market: "KC", notional: "500" }]), "#/s/trade/BUF");
  equal(hashForMode("pro", settleTrade(true, [{ market: "BUF", notional: "-900" }])!), "#/trade/BUF");
});

test("filters live in the address", () => {
  deepEqual(parseSimpleHash("#/s/players?q=mahomes&pos=QB"), { page: "players", arg: null, league: "pro" });
  deepEqual(parseSimpleHash("#/s/trade/kc?x=1"), { page: "trade", arg: "KC", league: "pro" });
  deepEqual(simpleQuery("#/s/players?q=mahomes&pos=QB"), { q: "mahomes", pos: "QB" });
  deepEqual(simpleQuery("#/s/players"), {});
  equal(simpleHref("players", null, { q: "mahomes", pos: "" }), "#/s/players?q=mahomes");
  equal(simpleHref("franchises", null, {}), "#/s/franchises");
  equal(toProHash("#/s/franchises?q=bills"), "#/franchises");
});

import { ApiError, sessionGone } from "../src/api/client.ts";

test("only a rejected session signs out", () => {
  equal(sessionGone(new ApiError(401, "unauthorized")), true);
  equal(sessionGone(new ApiError(0, "Can't reach the exchange")), false);
  equal(sessionGone(new ApiError(502, "Bad gateway")), false);
  equal(sessionGone(new Error("boom")), false);
});

import { chartSpan } from "../src/simple/calc.ts";
test("chartSpan minutes", () => equal(chartSpan(45 * 60), "in the past 45 minutes"));
test("chartSpan one hour", () => equal(chartSpan(3600), "in the past hour"));
test("chartSpan hours", () => { equal(chartSpan(2 * 3600), "in the past 2 hours"); equal(chartSpan(30 * 3600), "in the past 30 hours"); });
test("chartSpan days", () => { equal(chartSpan(5 * 86400), "in the past 5 days"); equal(chartSpan(86400 * 1.6), "in the past 38 hours"); });
test("chartSpan weeks", () => equal(chartSpan(20 * 86400), "in the past 3 weeks"));
test("chartSpan months", () => equal(chartSpan(120 * 86400), "in the past 4 months"));
test("chartSpan nothing yet", () => equal(chartSpan(0), "so far"));

test("game routes", () => {
  deepEqual(parseSimpleHash("#/s/games/401873066"), { page: "games", arg: "401873066", league: "pro" });
  deepEqual(parseSimpleHash("#/s/games"), { page: "games", arg: null, league: "pro" });
  deepEqual(parseSimpleHash("#/s/players/x"), { page: "players", arg: null, league: "pro" });
  equal(simpleHref("games", "401873066"), "#/s/games/401873066");
  equal(toSimpleHash("#/games/401873066"), "#/s/games/401873066");
  equal(toProHash("#/s/games/401873066"), "#/games/401873066");
  equal(toProHash("#/s/games"), "#/games");
});

import { spreadText, totalText, venueVolume, winSplit } from "../src/simple/game.ts";
import { compactUsd } from "../src/lib/format.ts";
test("spreadText favourite", () => equal(spreadText("Texans", -6.5), "Texans win by 7 or more"));
test("spreadText underdog", () => equal(spreadText("Colts", 3.5), "Colts lose by 3 or fewer, or win"));
test("totalText", () => equal(totalText(44.5), "45 or more points in total"));
test("venueVolume", () => {
  equal(venueVolume("polymarket", 589858, compactUsd), "$589.9K");
  equal(venueVolume("kalshi", 3065722, compactUsd), "3.07M contracts");
  equal(venueVolume("kalshi", null, compactUsd), "—");
});
test("winSplit adds to 100", () => { deepEqual(winSplit(0.155, 0.845), { away: 15, home: 85 }); deepEqual(winSplit(0.16, 0.85), { away: 15, home: 85 }); deepEqual(winSplit(null, 0.6), { away: 40, home: 60 }); deepEqual(winSplit(0.3, null), { away: 30, home: 70 }); deepEqual(winSplit(null, null), { away: null, home: null }); });

import { CHART_RANGES, rangeLabel, liveWindow } from "../src/simple/calc.ts";
test("chart ranges", () => deepEqual(CHART_RANGES.map((r) => r.label), ["1m", "1h", "1D", "1M", "1Y", "Lifetime"]));
test("rangeLabel uses the range when the data covers it", () => {
  equal(rangeLabel(60, 60), "in the past minute");
  equal(rangeLabel(3600, 3540), "in the past hour");
  equal(rangeLabel(86400, 86000), "in the past day");
  equal(rangeLabel(30 * 86400, 29 * 86400), "in the past month");
  equal(rangeLabel(365 * 86400, 360 * 86400), "in the past year");
});
test("rangeLabel says how far the data reaches when it falls short", () => {
  equal(rangeLabel(30 * 86400, 43 * 3600), "in the past 43 hours");
  equal(rangeLabel(null, 43 * 3600), "in the past 43 hours");
});
test("liveWindow starts at the price as of the cutoff", () => {
  deepEqual(liveWindow([{ time: 100, value: 1 }, { time: 130, value: 2 }, { time: 170, value: 3 }], 200, 60), [{ time: 140, value: 2 }, { time: 170, value: 3 }]);
});
test("liveWindow with nothing before the cutoff", () => deepEqual(liveWindow([{ time: 150, value: 2 }, { time: 190, value: 3 }], 200, 60), [{ time: 150, value: 2 }, { time: 190, value: 3 }]));
test("liveWindow sorts and keeps the last value per second", () => deepEqual(liveWindow([{ time: 190, value: 3 }, { time: 150, value: 2 }, { time: 190, value: 4 }], 200, 60), [{ time: 150, value: 2 }, { time: 190, value: 4 }]));

import { daysReachFurther } from "../src/simple/calc.ts";
test("1Y and Lifetime ask for days, with hours while the days are few", () => {
  const y = CHART_RANGES.find((r) => r.label === "1Y")!;
  deepEqual([y.tf, y.limit, y.fine], [86400, 366, { tf: 3600, limit: 720 }]);
  const l = CHART_RANGES.find((r) => r.label === "Lifetime")!;
  deepEqual([l.tf, l.limit, l.fine], [86400, 400, { tf: 3600, limit: 720 }]);
});
test("daysReachFurther only past the 30 days of hours", () => {
  const now = 100 * 86400;
  equal(daysReachFurther([{ time: now - 2 * 86400, value: 1 }], now), false);
  equal(daysReachFurther([{ time: now - 45 * 86400, value: 1 }], now), true);
  equal(daysReachFurther([], now), false);
});

import { leagueFromHash, parseProHash, proHref, simpleHref as sh, LEAGUE_NAME, LEAGUE_SHORT } from "../src/simple/route.ts";
test("college simple routes", () => {
  deepEqual(parseSimpleHash("#/s/college/trade/RUSSELL-ALA"), { page: "trade", arg: "RUSSELL-ALA", league: "college" });
  deepEqual(parseSimpleHash("#/s/college"), { page: "dashboard", arg: null, league: "college" });
  deepEqual(parseSimpleHash("#/s/college/franchises"), { page: "dashboard", arg: null, league: "college" });
  deepEqual(parseSimpleHash("#/s/college/players?team=ALA"), { page: "players", arg: null, league: "college" });
  equal(sh("players", null, { team: "TA&M" }, "college"), "#/s/college/players?team=TA%26M");
  equal(sh("trade", "RUSSELL-ALA", undefined, "college"), "#/s/college/trade/RUSSELL-ALA");
  equal(sh("games", null, undefined, "pro"), "#/s/games");
});
test("the league survives the Pro switch", () => {
  equal(toProHash("#/s/college/trade/RUSSELL-ALA"), "#/college/trade/RUSSELL-ALA");
  equal(toSimpleHash("#/college/games/401"), "#/s/college/games/401");
  equal(toSimpleHash("#/college/franchises"), "#/s/college/dashboard");
  equal(toProHash("#/s/college/franchises"), "#/college/dashboard");
  equal(hashForMode("pro", "#/s/college/players"), "#/college/players");
  equal(hashForMode("simple", "#/college/players"), "#/s/college/players");
  equal(hashForMode("simple", "#/s/college/players"), null);
  equal(hashForMode("pro", "#/college/players"), null);
});
test("leagueFromHash", () => {
  equal(leagueFromHash("#/s/college/players"), "college");
  equal(leagueFromHash("#/college/trade/X"), "college");
  equal(leagueFromHash("#/s/players"), "pro");
  equal(leagueFromHash("#/trade/KC"), "pro");
  equal(leagueFromHash(""), null);
  equal(leagueFromHash("#/"), null);
  equal(leagueFromHash("#/join"), null);
});
test("Pro routes carry the league", () => {
  deepEqual(parseProHash("#/college/trade/russell-ala"), { page: "trade", arg: "RUSSELL-ALA", league: "college" });
  deepEqual(parseProHash("#/college/franchises"), { page: "dashboard", arg: null, league: "college" });
  deepEqual(parseProHash("#/games/401"), { page: "games", arg: "401", league: "pro" });
  deepEqual(parseProHash(""), { page: "dashboard", arg: null, league: "pro" });
  equal(proHref("players", null, "college"), "#/college/players");
  equal(proHref("trade", "KC", "pro"), "#/trade/KC");
});
test("league names never name the pro league", () => {
  deepEqual([LEAGUE_NAME.pro, LEAGUE_NAME.college, LEAGUE_SHORT.pro, LEAGUE_SHORT.college], ["Pro football", "College football", "Pro", "College"]);
});

import { marketsOf } from "../src/simple/search.ts";
test("marketsOf keeps one league's open markets", () => {
  const ms = [{ symbol: "KC", league: "pro", delisted: false }, { symbol: "R-ALA", league: "college", delisted: false }, { symbol: "X-UGA", league: "college", delisted: true }, { symbol: "OLD", delisted: false }];
  deepEqual(marketsOf(ms as never[], "college").map((m: { symbol: string }) => m.symbol), ["R-ALA"]);
  deepEqual(marketsOf(ms as never[], "pro").map((m: { symbol: string }) => m.symbol), ["KC", "OLD"]);
});

test("a settlement reads as settled, with its gain", () => {
  const rows = activity([{ ts: 5, market: "RUSSELL-ALA", side: "sell", price: "2.5", qty: "6", fee: "0", realized: "3", role: "settlement" } as never], [], () => "Russell", (_s: string, v: string) => "$" + v + "M");
  equal(rows[0].text, "Settled 6 contracts of Russell at $2.5M as the market closed");
  equal(rows[0].amount, 3);
});

import { collegeBoardStats, topPlayers } from "../src/simple/calc.ts";
test("collegeBoardStats: the average player's move, the total, the count", () => {
  const s = collegeBoardStats([{ mark: 2, open24h: 1.6 }, { mark: 1, open24h: 1 }]);
  equal(s.players, 2);
  closeTo(s.total, 3);
  closeTo(s.avgChange, 0.125);
  equal(collegeBoardStats([]).avgChange, 0);
});
test("topPlayers: the most valuable first", () => deepEqual(topPlayers([{ symbol: "A", mark: 1 }, { symbol: "B", mark: 3 }, { symbol: "C", mark: 2 }], 2).map((m) => m.symbol), ["B", "C"]));

test("filterPlayers by conference", () => {
  const ms = [
    { symbol: "R-ALA", kind: "player" as const, name: "R", team: "ALA", pos: "QB", delisted: false, mark: 2 },
    { symbol: "S-OSU", kind: "player" as const, name: "S", team: "OSU", pos: "QB", delisted: false, mark: 3 },
  ];
  const confOf = { ALA: "SEC", OSU: "Big Ten" };
  deepEqual(filterPlayers(ms, () => [], { q: "", pos: "ALL", team: "ALL", hurt: false, conf: "SEC" }, confOf).list.map((m) => m.symbol), ["R-ALA"]);
  deepEqual(filterPlayers(ms, () => [], { q: "", pos: "ALL", team: "ALL", hurt: false, conf: "ALL" }, confOf).list.map((m) => m.symbol), ["S-OSU", "R-ALA"]);
});

import { settleTradeIn } from "../src/simple/route.ts";
test("the college trade page opens on your biggest college holding, else the top player", () => {
  const ms = [
    { symbol: "KC", league: "pro" as const, delisted: false, mark: 9 },
    { symbol: "R-ALA", league: "college" as const, delisted: false, mark: 2 },
    { symbol: "W-WVU", league: "college" as const, delisted: false, mark: 7 },
  ];
  const held = [{ market: "KC", notional: "900" }, { market: "R-ALA", notional: "-20" }];
  equal(settleTradeIn("college", true, held, ms), "#/s/college/trade/R-ALA");
  equal(settleTradeIn("college", true, [{ market: "KC", notional: "900" }], ms), "#/s/college/trade/W-WVU");
  equal(settleTradeIn("college", false, null, ms), "#/s/college/trade/W-WVU");
  equal(settleTradeIn("college", false, null, []), null, "wait for the markets");
  equal(settleTradeIn("college", true, null, ms), null, "wait for the account");
  equal(settleTradeIn("pro", true, held, ms), "#/s/trade/KC");
});

import { valuation } from "../src/lib/format.ts";
test("college prices show their finer steps; pro prices read as before", () => {
  equal(valuation({ kind: "player", priceDp: 3 }, 0.105), "$0.105M");
  equal(valuation({ kind: "player", priceDp: 3 }, 2.491), "$2.49M");
  equal(valuation({ kind: "player", priceDp: 2 }, 152.3), "$152.3M");
  equal(valuation({ kind: "player", priceDp: 2 }, 0.85), "$0.9M");
  equal(valuation({ kind: "team", priceDp: 3 }, 9.349), "$9.35B");
});

import { initialsOf } from "../src/lib/format.ts";
test("initials: two letters, suffixes dropped, the same in every mark", () => {
  equal(initialsOf("Marcellous Hawkins Jr."), "MH");
  equal(initialsOf("Joseph Himon II"), "JH");
  equal(initialsOf("Cardae Mack"), "CM");
  equal(initialsOf("Patrick Mahomes"), "PM");
});

import { LEAGUES } from "../src/simple/route.ts";
test("spain routes: its own prefix, and it keeps the clubs page", () => {
  deepEqual(parseSimpleHash("#/s/spain/trade/mbappe-rma"), { page: "trade", arg: "MBAPPE-RMA", league: "spain" });
  deepEqual(parseSimpleHash("#/s/spain/franchises"), { page: "franchises", arg: null, league: "spain" });
  deepEqual(parseSimpleHash("#/s/spain"), { page: "dashboard", arg: null, league: "spain" });
  equal(sh("players", null, { team: "RMA" }, "spain"), "#/s/spain/players?team=RMA");
  equal(toProHash("#/s/spain/franchises"), "#/spain/franchises");
  equal(toSimpleHash("#/spain/games/401882805"), "#/s/spain/games/401882805");
  equal(hashForMode("pro", "#/s/spain/players"), "#/spain/players");
  equal(hashForMode("simple", "#/spain/players"), "#/s/spain/players");
  equal(leagueFromHash("#/s/spain/players"), "spain");
  equal(leagueFromHash("#/spain"), "spain");
  deepEqual(parseProHash("#/spain/trade/rma"), { page: "trade", arg: "RMA", league: "spain" });
  equal(proHref("players", null, "spain"), "#/spain/players");
});
test("three leagues: pro and college football by sport, La Liga by its name", () => {
  deepEqual(LEAGUES, ["pro", "college", "spain"]);
  deepEqual([LEAGUE_NAME.spain, LEAGUE_SHORT.spain], ["La Liga", "La Liga"]);
});
test("the Spanish trade page opens on your biggest Spanish holding, else the most valuable club", () => {
  const ms = [
    { symbol: "KC", league: "pro" as const, kind: "team" as const, delisted: false, mark: 9 },
    { symbol: "RMA", league: "spain" as const, kind: "team" as const, delisted: false, mark: 6.9 },
    { symbol: "BAR", league: "spain" as const, kind: "team" as const, delisted: false, mark: 5.8 },
    { symbol: "YAMAL-BAR", league: "spain" as const, kind: "player" as const, delisted: false, mark: 192 },
  ];
  equal(settleTradeIn("spain", false, null, ms), "#/s/spain/trade/RMA", "a club, not the priciest player in $M");
  equal(settleTradeIn("spain", true, [{ market: "YAMAL-BAR", notional: "500" }, { market: "KC", notional: "9000" }], ms), "#/s/spain/trade/YAMAL-BAR");
});
test("marketsOf keeps the Spanish markets apart", () => {
  const ms = [{ symbol: "KC", league: "pro", delisted: false }, { symbol: "RMA", league: "spain", delisted: false }];
  deepEqual(marketsOf(ms as never[], "spain").map((m: { symbol: string }) => m.symbol), ["RMA"]);
  deepEqual(marketsOf(ms as never[], "pro").map((m: { symbol: string }) => m.symbol), ["KC"]);
});

import { ordinal } from "../src/lib/format.ts";
test("ordinal places in the table", () => {
  deepEqual([1, 2, 3, 4, 11, 12, 13, 20, 21, 22, 23].map(ordinal), ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "20th", "21st", "22nd", "23rd"]);
});

import { wholePercents } from "../src/simple/calc.ts";
test("three result prices become whole percents that add up to 100", () => {
  deepEqual(wholePercents([0.655, 0.135, 0.215]), [65, 14, 21], "65.2, 13.4, 21.4 after scaling to one");
  deepEqual(wholePercents([0.31, 0.41, 0.28]), [31, 41, 28]);
  deepEqual(wholePercents([1 / 3, 1 / 3, 1 / 3]), [34, 33, 33]);
  deepEqual(wholePercents([0.6, 0.4]), [60, 40]);
  deepEqual(wholePercents([0, 0]), [0, 0]);
});
