import { useAtomValue, useSetAtom } from "jotai";
import { useEffect, useState } from "react";
import { api } from "../api/client";
import type { MarketSummary, Me, OrderAck, Position } from "../api/types";
import { MarketIdent, Sparkline, StatusPill } from "../components/common";
import { num, ordinal, pct, signedUsd, tone, usd, valuation } from "../lib/format";
import { allTeamsAtom, marketMapAtom, meAtom, sparklinesAtom } from "../state/atoms";
import { useToast } from "../state/live";
import { hourlyFunding } from "./calc";
import { closeResult } from "./results";
import { simpleHref, tradeHref } from "./route";

type Identity = Pick<MarketSummary, "kind" | "image" | "name" | "symbol" | "team" | "pos" | "league">;

/** A team code's team in one league: the pro "MIA" and Miami (FL) share a code. */
export function useTeamsOf(league: "pro" | "college" | "spain" | undefined) {
  return useAtomValue(allTeamsAtom)[league ?? "pro"];
}

/** The line under a name: "Team · 8–2" for a franchise, "Club · 2nd · 30 pts" for a La Liga club,
 *  "QB · Chiefs" for a player, "QB · Alabama" in college, "FWD · Real Madrid" in Spain. */
export function useIdentSub() {
  const all = useAtomValue(allTeamsAtom);
  return (m: Identity) => {
    const league = m.league ?? "pro";
    if (m.kind === "team") {
      if (league === "spain") return clubLine(all.spain[m.team]);
      const record = all.pro[m.symbol]?.record;
      return record ? `Team · ${record}` : "Team";
    }
    const t = all[league][m.team]?.team;
    return `${m.pos ?? "Player"} · ${t?.short ?? m.team}`;
  };
}

/** "Club · 2nd · 30 pts": a club's place and points in the table. */
export function clubLine(row: { standing: { seed: number | null } | null; points?: number | null } | undefined): string {
  const place = row?.standing?.seed;
  if (!place) return "Club";
  return `Club · ${ordinal(place)} · ${row?.points ?? 0} pts`;
}



/** A short name for buttons: "Chiefs", "Mahomes". */
export function useShortName() {
  const all = useAtomValue(allTeamsAtom);
  return (m: Pick<MarketSummary, "kind" | "name" | "symbol"> & { team?: string; league?: MarketSummary["league"] }) => {
    if (m.kind === "team") return (m.league === "spain" ? all.spain[m.team ?? ""] : all.pro[m.symbol])?.team.short ?? m.name;
    const words = m.name.replace(/\s+(Jr|Sr|II|III|IV)\.?$/i, "").split(/\s+/);
    return words[words.length - 1] ?? m.name;
  };
}

/** The holding cost in plain words, from a signed dollars-per-hour figure. */
export function holdingCost(perHour: number): string {
  if (Math.abs(perHour) < 0.005) return "No holding cost right now";
  return perHour > 0 ? `You pay about ${usd(perHour)} an hour` : `You earn about ${usd(-perHour)} an hour`;
}

/** Today's change as a phrase with its colour. */
export function TodayChange({ v }: { v: number }) {
  const t = tone(parseFloat((v * 100).toFixed(2)));
  return <span className={`s-change ${t}`}>{pct(v)} today</span>;
}

export function MarketCard({ m }: { m: MarketSummary }) {
  const sparks = useAtomValue(sparklinesAtom);
  const sub = useIdentSub();
  return (
    <a className="s-card s-card--link s-mcard" href={simpleHref("trade", m.symbol)}>
      <MarketIdent
        m={m}
        size={36}
        sub={
          <>
            {sub(m)} <StatusPill status={m.status} short />
          </>
        }
      />
      <div className="s-mcard__row">
        <div className="s-mcard__px">
          <b>{valuation(m, m.mark)}</b>
          <TodayChange v={m.change24h} />
        </div>
        <Sparkline data={sparks[m.symbol]} width={112} height={40} />
      </div>
    </a>
  );
}

export function MarketCardSkeleton() {
  return (
    <div className="s-card s-mcard s-mcard--skeleton" aria-hidden="true">
      <span className="s-skel" style={{ width: "60%", height: 20 }} />
      <span className="s-skel" style={{ width: "40%", height: 28, marginTop: 24 }} />
    </div>
  );
}

/** `here`: shown on its own market's page, so no link back to it. */
export function PositionCard({ p, here = false }: { p: Position; here?: boolean }) {
  const markets = useAtomValue(marketMapAtom);
  const setMe = useSetAtom(meAtom);
  const toast = useToast();
  const sub = useIdentSub();
  const [busy, setBusy] = useState(false);

  const m = markets.get(p.market);
  const ident: Identity = m ?? { kind: p.kind, image: p.image, name: p.name, symbol: p.market, team: p.team, pos: null };
  const size = num(p.size);
  const up = size > 0;
  const gain = num(p.upnl);
  const perHour = m ? hourlyFunding(size, m.mark, num(m.mult), m.funding.predicted, m.funding.intervalSecs) : 0;
  const shape = { kind: p.kind, priceDp: p.priceDp };
  const liq = p.liqPrice ? num(p.liqPrice) : null;

  const close = async () => {
    setBusy(true);
    try {
      const r = await api<{ ack: OrderAck; me: Me }>("/api/close", { market: p.market });
      setMe(r.me);
      toast(closeResult(r.ack, Math.abs(size), p.name, r.ack.avgPrice ? valuation(shape, num(r.ack.avgPrice)) : undefined));
    } catch (e) {
      toast({ title: `Couldn't close ${p.name}`, body: (e as Error).message, tone: "down" });
    } finally {
      setBusy(false);
    }
  };

  return (
    <article className="s-card s-pos">
      <div className="s-pos__head">
        <a className="s-pos__name" href={tradeHref(p.market, ident.league)}>
          <MarketIdent m={ident} size={36} sub={sub(ident)} />
        </a>
        {ident.league && ident.league !== "pro" && <span className="s-tag">{ident.league === "college" ? "College" : "La Liga"}</span>}
        <span className={`s-dir ${up ? "up" : "down"}`}>
          {up ? "Long" : "Short"} · {p.leverage}×
        </span>
      </div>
      <div className="s-pos__gain">
        <b className={tone(gain)}>{signedUsd(gain)}</b>
        <span className={tone(gain)}>{pct(p.upnlPct, 1)}</span>
      </div>
      <dl className="s-facts">
        <div>
          <dt>Worth</dt>
          <dd>{usd(Math.abs(num(p.notional)))}</dd>
        </div>
        <div>
          <dt>You put in</dt>
          <dd>{usd(p.margin)}</dd>
        </div>
        <div>
          <dt>{up ? "Closed out if it falls to" : "Closed out if it rises to"}</dt>
          <dd>{liq ? valuation(shape, liq) : "No close-out price"}</dd>
        </div>
      </dl>
      <p className="s-pos__cost">{holdingCost(perHour)}</p>
      <div className="s-pos__actions">
        {!here && (
          <a className="s-btn s-btn--tonal s-btn--sm" href={tradeHref(p.market, ident.league)}>
            Open
          </a>
        )}
        <button type="button" className="s-btn s-btn--tonal s-btn--sm" onClick={close} disabled={busy}>
          {busy ? "Closing…" : "Close"}
        </button>
      </div>
    </article>
  );
}

/** Whether a media query matches now, kept up to date. */
export function useMediaQuery(query: string): boolean {
  const [match, setMatch] = useState(() => typeof matchMedia !== "undefined" && matchMedia(query).matches);
  useEffect(() => {
    const mq = matchMedia(query);
    const on = () => setMatch(mq.matches);
    on();
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [query]);
  return match;
}
