import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { useCallback, useEffect, useState } from "react";
import { api } from "../api/client";
import type { Game, MarketDetail, Me, OpenOrder, OrderAck } from "../api/types";
import { PlayerMark, StatusPill, TeamMark } from "../components/common";
import { compactUsd, num, pct, qty, tone, valuation } from "../lib/format";
import { advancedStatsAtom, marketMapAtom, meAtom, subscriptionAtom } from "../state/atoms";
import { useToast } from "../state/live";
import { PositionCard, TodayChange, useIdentSub, useTeamsOf } from "./parts";
import { MarketList } from "./MarketList";
import { useMediaQuery } from "./parts";
import { closeResult } from "./results";
import { simpleHref } from "./route";
import { SimpleChart } from "./SimpleChart";
import { ClosedBox, TradeBox } from "./TradeBox";

function gameLine(g: Game | null, team: string, teamName: (abbr: string) => string): string | null {
  if (!g) return null;
  const home = g.home.abbr === team;
  const opp = teamName(home ? g.away.abbr : g.home.abbr);
  const where = home ? "vs" : "at";
  if (g.state === "in") {
    const us = home ? g.home.score : g.away.score;
    const them = home ? g.away.score : g.home.score;
    return `Playing now ${where} ${opp}${us !== null && them !== null ? `, ${us}–${them}` : ""}`;
  }
  if (g.state === "post") return null;
  const day = new Date(g.ts * 1000).toLocaleString("en-US", { weekday: "short", month: "short", day: "numeric" });
  return `${day} ${where} ${opp}`;
}

export function Orders({ orders, kind, dp = 2 }: { orders: OpenOrder[]; kind: "team" | "player"; dp?: number }) {
  const setMe = useSetAtom(meAtom);
  const toast = useToast();
  const cancel = async (id: number) => {
    try {
      const r = await api<{ me: Me }>("/api/cancel", { orderId: id });
      setMe(r.me);
      toast({ title: "Order cancelled" });
    } catch (e) {
      toast({ title: "Couldn't cancel that order", body: (e as Error).message, tone: "down" });
    }
  };
  return (
    <section className="s-card s-orders" aria-label="Orders waiting for your price">
      <h2 className="s-orders__title">Waiting for your price</h2>
      <ul>
        {orders.map((o) => {
          const n = num(o.remaining);
          return (
            <li key={o.id}>
              <span>
                <b className={o.side === "buy" ? "up" : "down"}>{o.side === "buy" ? "Long" : "Short"}</b> · {qty(n)} contract{n === 1 ? "" : "s"} at{" "}
                {valuation({ kind, priceDp: dp }, num(o.price))}
              </span>
              <button type="button" className="s-btn s-btn--tonal s-btn--sm" onClick={() => cancel(o.id)}>
                Cancel
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export function TradePage({ symbol }: { symbol: string }) {
  const markets = useAtomValue(marketMapAtom);
  const [me, setMe] = useAtom(meAtom);
  const setSub = useSetAtom(subscriptionAtom);
  const openStats = useSetAtom(advancedStatsAtom);
  const toast = useToast();
  const sub = useIdentSub();
  const leagueTeams = useTeamsOf(markets.get(symbol)?.league);
  const [detail, setDetail] = useState<MarketDetail | null>(null);
  const [closing, setClosing] = useState(false);
  const [listOpen, setListOpen] = useState(false);
  const wide = useMediaQuery("(min-width: 1360px)");
  const closeList = useCallback(() => setListOpen(false), []);
  const m = markets.get(symbol);

  useEffect(() => {
    setSub(symbol);
    return () => setSub(null);
  }, [symbol, setSub]);

  useEffect(() => {
    let stop = false;
    setDetail(null);
    const load = () =>
      api<MarketDetail>(`/api/market/${encodeURIComponent(symbol)}`)
        .then((d) => !stop && setDetail(d))
        .catch(() => undefined);
    load();
    const id = window.setInterval(load, 30_000);
    return () => {
      stop = true;
      window.clearInterval(id);
    };
  }, [symbol]);

  useEffect(() => {
    if (m) document.title = `${m.name} ${valuation(m, m.mark)} · Franchise`;
    return () => {
      document.title = "Franchise";
    };
  }, [m?.name, m?.mark]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!m) {
    return (
      <div className="s-page">
        {markets.size === 0 ? (
          <div className="s-market__loading" aria-busy="true">
            <span className="s-skel" style={{ width: 260, height: 48 }} />
            <span className="s-skel" style={{ width: "100%", height: 320, marginTop: 24 }} />
          </div>
        ) : (
          <div className="s-empty s-card">
            <h3>We couldn't find that market</h3>
            <p>It may have a different name. Find the team or player in the lists instead.</p>
            <a className="s-btn s-btn--primary" href={simpleHref("players")}>
              See all players
            </a>
          </div>
        )}
      </div>
    );
  }

  const position = me?.positions.find((p) => p.market === symbol);
  const orders = me?.orders.filter((o) => o.market === symbol) ?? [];
  const teamName = (abbr: string) => leagueTeams[abbr]?.team.short ?? abbr;
  const college = m.league === "college";
  const school = college ? leagueTeams[m.team] : undefined;
  const schoolPlayers = college ? [...markets.values()].filter((x) => x.league === "college" && !x.delisted && x.team === m.team).length : 0;
  const gap = m.anchor > 0 ? m.mark / m.anchor - 1 : 0;
  const nextGame = gameLine(detail?.nextGame ?? null, m.team || m.symbol, teamName);
  const facts: { label: string; value: string; note?: string }[] = [
    {
      label: "Fair value",
      value: m.anchor > 0 ? valuation(m, m.anchor) : "—",
      note: m.anchor > 0 ? (Math.abs(gap) < 0.0005 ? "The price is at fair value" : `The price is ${pct(Math.abs(gap), 1, false)} ${gap > 0 ? "above" : "below"} it`) : undefined,
    },
    { label: "Today's range", value: m.low24h > 0 && m.high24h > 0 ? `${valuation(m, m.low24h)} – ${valuation(m, m.high24h)}` : "—" },
    { label: "Traded today", value: compactUsd(m.volume24h) },
    { label: "Held by traders", value: compactUsd(m.openInterestUsd) },
    { label: "Max leverage", value: `${m.maxLeverage}×`, note: m.kind === "player" && m.status !== "Active" ? "Lower while injured" : undefined },
    { label: "Next game", value: nextGame ?? "None scheduled" },
  ];
  const roster = m.kind === "team" ? (detail?.roster ?? []).slice().sort((a, b) => b.mark - a.mark) : [];
  // a pro player plays for a franchise you can trade, a Spanish player for a club you can;
  // a college player for a school you can't
  const club = m.kind === "player" && !college ? markets.get(m.league === "spain" ? (leagueTeams[m.team]?.symbol ?? m.team) : m.team) : undefined;

  const closeAll = async () => {
    setClosing(true);
    try {
      const r = await api<{ ack: OrderAck; me: Me }>("/api/close", { market: symbol });
      setMe(r.me);
      toast(closeResult(r.ack, Math.abs(num(position?.size)), m.name, r.ack.avgPrice ? valuation(m, num(r.ack.avgPrice)) : undefined));
    } catch (e) {
      toast({ title: `Couldn't close ${m.name}`, body: (e as Error).message, tone: "down" });
    } finally {
      setClosing(false);
    }
  };

  return (
    <div className="s-page s-page--wide s-market">
      <button type="button" className="s-btn s-btn--tonal s-btn--sm s-trade-switch" aria-expanded={listOpen} aria-controls="s-trade-drawer" onClick={() => setListOpen((v) => !v)}>
        {listOpen ? "Hide the list" : "Change market"}
      </button>
      {listOpen && !wide && (
        <div className="s-trade-drawer" id="s-trade-drawer">
          <MarketList current={symbol} onPick={closeList} />
        </div>
      )}
      <div className="s-trade-grid">
        {wide && (
          <aside className="s-trade-grid__list" aria-label="All markets">
            <MarketList current={symbol} />
          </aside>
        )}
        <div className="s-market__main">
          <header className="s-market__head">
            <div className="s-market__top">
              <div className="ident">
                <span className="ident-mark" style={{ width: m.kind === "team" ? 55 : 48 }}>
                  {m.kind === "team" ? <TeamMark abbr={m.team || m.symbol} size={48} league={m.league} /> : <PlayerMark name={m.name} team={m.team} src={m.image} size={48} league={m.league} />}
                </span>
                <span className="ident-text">
                  <h1>{m.name}</h1>
                  <small>
                    {sub(m)} <StatusPill status={m.status} />
                  </small>
                </span>
              </div>
              {/* Pro's panel: a player's game log, career and splits, or a franchise's history */}
              <button type="button" className="s-btn s-btn--tonal s-btn--sm s-market__stats" aria-haspopup="dialog" onClick={() => openStats(m.symbol)}>
                Advanced stats
              </button>
            </div>
            <div className="s-market__px">
              <b>{valuation(m, m.mark)}</b>
              <TodayChange v={m.change24h} />
            </div>
          </header>
          <SimpleChart symbol={symbol} />
          <dl className="s-factgrid">
            {facts.map((f) => (
              <div key={f.label}>
                <dt>{f.label}</dt>
                <dd>{f.value}</dd>
                {f.note && <dd className="s-factgrid__note">{f.note}</dd>}
              </div>
            ))}
          </dl>
          {position && (
            <div className="s-market__hold">
              <h2 className="s-h3">What you hold</h2>
              <PositionCard p={position} here />
            </div>
          )}
          {orders.length > 0 && <Orders orders={orders} kind={m.kind} dp={m.priceDp} />}
        </div>
        <aside className="s-market__side">
          {m.delisted ? <ClosedBox m={m} holding={Boolean(position)} busy={closing} onClose={closeAll} /> : <TradeBox m={m} />}
        </aside>
      </div>
      {(club || school || roster.length > 0) && (
        <div className="s-trade-more">
        {school && (
          <a className="s-card s-card--link s-club" href={simpleHref("players", null, { team: m.team })}>
            <TeamMark abbr={m.team} size={36} league="college" />
            <span>
              <small>Plays for</small>
              <b>{school.team.name}</b>
            </span>
            <span className="s-club__px">
              <b>{school.record ?? ""}</b>
              <small>{schoolPlayers === 1 ? "1 player to trade" : `See all ${schoolPlayers} players`}</small>
            </span>
          </a>
        )}
        {club && (
          <a className="s-card s-card--link s-club" href={simpleHref("trade", club.symbol)}>
            <TeamMark abbr={club.team || club.symbol} size={36} league={club.league} />
            <span>
              <small>Plays for</small>
              <b>{club.name}</b>
            </span>
            <span className="s-club__px">
              <b>{valuation(club, club.mark)}</b>
              <TodayChange v={club.change24h} />
            </span>
          </a>
        )}
        {roster.length > 0 && (
          <section className="s-roster" aria-labelledby="s-roster-h">
            <h2 className="s-h3" id="s-roster-h">
              {m.league === "spain" ? "Players at this club" : "Players on this team"}
            </h2>
            <ul className="s-card">
              {roster.map((r) => {
                const pm = markets.get(r.symbol);
                return (
                  <li key={r.symbol}>
                    <a href={simpleHref("trade", r.symbol)}>
                      <PlayerMark name={r.name} team={m.team || m.symbol} src={r.image} size={32} league={m.league} />
                      <span className="s-roster__name">
                        <b>{r.name}</b>
                        <small>
                          {r.pos} <StatusPill status={r.status} short />
                        </small>
                      </span>
                      <span className="s-roster__px">
                        <b>{valuation({ kind: "player", priceDp: 2 }, pm?.mark ?? r.mark)}</b>
                        {pm && <small className={tone(parseFloat((pm.change24h * 100).toFixed(2)))}>{pct(pm.change24h)}</small>}
                      </span>
                    </a>
                  </li>
                );
              })}
            </ul>
          </section>
        )}
        </div>
      )}
    </div>
  );
}
