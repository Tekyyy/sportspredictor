import { useAtomValue, useSetAtom } from "jotai";
import { memo, useEffect, useMemo, useState } from "react";
import { api } from "../api/client";
import type { MarketDetail, MarketSummary, Pos } from "../api/types";
import { Change, MarketIdent, SectionHead, StatusPill, TeamOptionMark } from "../components/common";
import { Dropdown } from "../components/Dropdown";
import { SearchIcon } from "../components/icons";
import { annualized, compactUsd, countdown, intervalLabel, pct, price, rate, valuation } from "../lib/format";
import { advancedStatsAtom, href, leagueAtom, leagueMarketsAtom, leagueTeamsAtom, marketMapAtom, subscriptionAtom } from "../state/atoms";
import { setHash } from "../simple/mode";
import { proHref } from "../simple/route";
import { AccountPanel } from "../trade/AccountPanel";
import { MarketIntel } from "../trade/MarketIntel";
import { OrderBook } from "../trade/OrderBook";
import { OrderTicket } from "../trade/OrderTicket";
import { PriceChart } from "../trade/PriceChart";

type ListTab = "team" | "player";
const POSITIONS: Pos[] = ["QB", "RB", "WR", "TE", "EDGE", "DL", "LB", "CB", "S"];
const COLLEGE_POSITIONS: Pos[] = ["QB", "RB", "WR", "TE"];
const SOCCER_POSITIONS: Pos[] = ["FWD", "MID", "DEF", "GK"];

/** One list row. Memoised on what it shows, so a 500-row list doesn't
 *  re-render every row on every market tick. */
const MarketRow = memo(
  function MarketRow({ m, current, onPick }: { m: MarketSummary; current: boolean; onPick?: () => void }) {
    return (
      <a href={href("trade", m.symbol)} className="mrow" aria-current={current ? "true" : undefined} onClick={onPick}>
        <MarketIdent m={m} size={32} sub={m.kind === "team" ? m.symbol : `${m.pos} · ${m.team}${m.status !== "Active" ? ` · ${m.status}` : ""}`} />
        <span className="mrow-px">
          <b className="num">{valuation(m, m.mark)}</b>
          <Change v={m.change24h} />
        </span>
      </a>
    );
  },
  (a, b) =>
    a.current === b.current &&
    a.m.symbol === b.m.symbol &&
    a.m.mark.toFixed(4) === b.m.mark.toFixed(4) &&
    a.m.change24h.toFixed(4) === b.m.change24h.toFixed(4) &&
    a.m.status === b.m.status &&
    a.m.image === b.m.image,
);

function MarketList({ current, onPick }: { current: string; onPick?: () => void }) {
  const markets = useAtomValue(leagueMarketsAtom);
  const teams = useAtomValue(leagueTeamsAtom);
  const league = useAtomValue(leagueAtom);
  const college = league === "college";
  const spain = league === "spain";
  const cur = useAtomValue(marketMapAtom).get(current);
  const [picked, setTab] = useState<ListTab>(cur?.kind ?? "team");
  // college lists players only
  const tab: ListTab = college ? "player" : picked;
  const [q, setQ] = useState("");
  const [pos, setPos] = useState<Pos | "ALL">("ALL");
  const [team, setTeam] = useState<string>("ALL");
  useEffect(() => {
    if (cur) setTab(cur.kind);
  }, [cur?.kind]); // eslint-disable-line react-hooks/exhaustive-deps
  const teamOptions = useMemo(() => Object.values(teams).map((t) => t.team).sort((a, b) => a.name.localeCompare(b.name)), [teams]);

  const rows = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return markets
      .filter((m) => m.kind === tab)
      .filter((m) => tab === "team" || pos === "ALL" || m.pos === pos)
      .filter((m) => tab === "team" || team === "ALL" || m.team === team)
      .filter((m) => !needle || m.symbol.toLowerCase().includes(needle) || m.name.toLowerCase().includes(needle) || m.team.toLowerCase() === needle)
      .sort((a, b) => b.volume24h - a.volume24h || b.anchor - a.anchor);
  }, [markets, tab, q, pos, team]);

  return (
    <div className="card mlist">
      <div className="tabs" role="tablist">
        {!college && (
          <button role="tab" aria-selected={tab === "team"} onClick={() => setTab("team")}>
            {spain ? "Clubs" : "Franchises"}
            <span className="count">{markets.filter((m) => m.kind === "team").length || (spain ? 20 : 32)}</span>
          </button>
        )}
        <button role="tab" aria-selected={tab === "player"} onClick={() => setTab("player")}>Players<span className="count">{markets.filter((m) => m.kind === "player").length}</span></button>
      </div>
      <div className="mlist-filters">
        <label className="search">
          <SearchIcon />
          <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={tab === "team" ? (spain ? "Search clubs" : "Search teams") : "Search players"} aria-label="Search markets" />
        </label>
        {tab === "player" && (
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
            <Dropdown
              ariaLabel="Position"
              value={pos}
              options={[{ value: "ALL", label: "All positions", sep: true }, ...(college ? COLLEGE_POSITIONS : spain ? SOCCER_POSITIONS : POSITIONS).map((p) => ({ value: p, label: p }))]}
              onChange={(v) => setPos(v as Pos | "ALL")}
            />
            <Dropdown
              ariaLabel={college ? "School" : spain ? "Club" : "Team"}
              value={team}
              options={[
                { value: "ALL", label: college ? "All schools" : spain ? "All clubs" : "All teams", sep: true },
                ...teamOptions.map((t) => ({ value: t.abbr, label: t.short, mark: <TeamOptionMark abbr={t.abbr} league={league} /> })),
              ]}
              onChange={setTeam}
            />
          </div>
        )}
      </div>
      <div className="mlist-rows">
        {rows.length === 0 && <div className="empty">No markets match those filters.</div>}
        {rows.map((m) => (
          <MarketRow key={m.symbol} m={m} current={m.symbol === current} onPick={onPick} />
        ))}
      </div>
    </div>
  );
}

/** The market as the page's headline: its name, the price set in the display face, and its
 *  figures on one hairline strip (the dashboard's), not a boxed card. */
function MarketHeader({ m, listOpen, onBrowse }: { m: MarketSummary; listOpen: boolean; onBrowse: () => void }) {
  const openStats = useSetAtom(advancedStatsAtom);
  const dp = m.kind === "team" ? 3 : 2;
  const prem = m.mark / m.anchor - 1;
  const f = m.funding;
  return (
    <header className="term-head">
      <div className="term-head-top">
        <div className="term-id">
          <button className="btn btn-sm term-browse" onClick={onBrowse} aria-expanded={listOpen}>
            {listOpen ? "Hide markets" : "All markets"}
          </button>
          <MarketIdent
            m={m}
            size={48}
            sub={m.kind === "team" ? `${m.symbol}-PERP · whole-${m.league === "spain" ? "club" : "franchise"} valuation in $B` : `${m.symbol}-PERP · ${m.pos} · ${m.team} · ${m.league === "spain" ? "transfer value" : "market value"} in $M`}
          />
          <button className="btn btn-sm term-stats-btn" onClick={() => openStats(m.symbol)}>
            Advanced stats
          </button>
          <div className="term-pills">
            {m.gameWindow && <span className="pill live">Game day</span>}
            <StatusPill status={m.status} />
            {m.delisted && <span className="pill crit">Delisted</span>}
          </div>
        </div>
        <div className="term-px">
          <b className="num">{price(m.mark, dp)}</b>
          <span><Change v={m.change24h} /> <span className="dim">24h</span></span>
        </div>
      </div>
      <dl className="term-stats">
        <div><dt><i className="lg-swatch" style={{ background: "var(--series-1)" }} />Oracle</dt><dd className="num">{price(m.index, dp)}</dd></div>
        <div><dt><i className="lg-swatch dashed" style={{ borderColor: "var(--series-2)" }} />Fair value</dt><dd className="num">{price(m.anchor, dp)}</dd></div>
        <div><dt>Mark vs fair</dt><dd className={`num ${prem >= 0 ? "up" : "down"}`}>{pct(prem)}</dd></div>
        <div><dt>24h range</dt><dd className="num">{price(m.low24h, dp)} – {price(m.high24h, dp)}</dd></div>
        <div><dt>24h volume</dt><dd className="num">{compactUsd(m.volume24h)}</dd></div>
        <div><dt>Open interest</dt><dd className="num">{compactUsd(m.openInterestUsd)}</dd></div>
        <div>
          <dt>Funding / {intervalLabel(f.intervalSecs)}</dt>
          <dd className={`num ${f.predicted >= 0 ? "down" : "up"}`} title={`${pct(annualized(f.predicted, f.intervalSecs), 1)} annualised`}>
            {rate(f.predicted)} <span className="dim">· {countdown(f.nextTs)}</span>
          </dd>
        </div>
        <div><dt>Max leverage</dt><dd className="num">{m.maxLeverage}×</dd></div>
      </dl>
    </header>
  );
}

export function TradePage({ symbol }: { symbol: string | null }) {
  const markets = useAtomValue(marketMapAtom);
  const league = useAtomValue(leagueAtom);
  const leagueList = useAtomValue(leagueMarketsAtom);
  const setSub = useSetAtom(subscriptionAtom);
  // with no market named: Dallas in pro, the most valuable player in college, the most valuable club in Spain
  const pool = league === "spain" ? leagueList.filter((m) => m.kind === "team") : leagueList;
  const fallback = league === "pro" ? "DAL" : pool.reduce<string | null>((best, m) => (!best || m.mark > (markets.get(best)?.mark ?? 0) ? m.symbol : best), null) ?? "DAL";
  const sym = symbol && markets.has(symbol) ? symbol : symbol ?? fallback;
  const market = markets.get(sym);
  // a market shown under the other league's address (an old link) moves to its own league
  const own = symbol ? (markets.get(symbol)?.league ?? (markets.size ? "pro" : null)) : null;
  useEffect(() => {
    if (symbol && own && own !== league) setHash(proHref("trade", symbol, own));
  }, [symbol, own, league]);
  const [detail, setDetail] = useState<MarketDetail | null>(null);
  const [listOpen, setListOpen] = useState(false);

  useEffect(() => {
    setSub(sym);
    return () => setSub(null);
  }, [sym, setSub]);

  useEffect(() => {
    let stop = false;
    setDetail(null);
    const load = () =>
      api<MarketDetail>(`/api/market/${encodeURIComponent(sym)}`)
        .then((d) => !stop && setDetail(d))
        .catch(() => undefined);
    load();
    const id = window.setInterval(load, 10_000);
    return () => {
      stop = true;
      window.clearInterval(id);
    };
  }, [sym]);

  useEffect(() => {
    if (market) document.title = `${market.symbol} ${price(market.mark, market.kind === "team" ? 3 : 2)} · Franchise`;
    return () => {
      document.title = "Franchise";
    };
  }, [market?.symbol, market?.mark]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!market) {
    return (
      <div className="page">
        {markets.size === 0 ? <div className="card" style={{ height: 400 }}><div className="skeleton" style={{ height: "100%" }} /></div> : <div className="card empty"><b>No market called {sym}</b><a href={href("trade", "DAL")}>Go to the Cowboys</a></div>}
      </div>
    );
  }

  return (
    <div className="term-page">
      <MarketHeader m={market} listOpen={listOpen} onBrowse={() => setListOpen((v) => !v)} />

      {/* the terminal as one app window: the list, the chart, the ticket and the book are its panes */}
      <div className="term">
        <aside className={`term-list${listOpen ? " open" : ""}`}>
          <MarketList current={sym} onPick={() => setListOpen(false)} />
        </aside>
        <section className="term-chart" aria-label="Price chart">
          <PriceChart market={market} anchorHistory={detail?.anchorHistory ?? []} />
        </section>
        <aside className="term-side">
          <OrderTicket market={market} />
        </aside>
        <section className="term-book" aria-label="Order book and trades">
          <OrderBook market={market} />
        </section>
      </div>

      <AccountPanel focus={sym} />

      <section className="term-sec">
        <SectionHead title="Why it trades here." note={market.kind === "team" ? `The ${market.league === "spain" ? "club" : "franchise"} model, the funding legs and the next game.` : "The player model, the funding legs and the next game."} />
        <div className="lit lit-wide">
          <MarketIntel d={detail && detail.summary.symbol === sym ? { ...detail, summary: market } : null} market={market} />
        </div>
      </section>
    </div>
  );
}
