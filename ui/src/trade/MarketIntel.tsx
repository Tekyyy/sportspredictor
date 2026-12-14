import { useAtomValue, useSetAtom } from "jotai";
import type { MarketDetail, MarketSummary, PlayerValuation, SoccerValuation, TeamValuation } from "../api/types";
import { PlayerMark, StatusPill, TeamMark } from "../components/common";
import { annualized, compactUsd, countdown, intervalLabel, kickoff, ordinal, pct, rate } from "../lib/format";
import { advancedStatsAtom, href, leagueAtom, leagueTeamsAtom } from "../state/atoms";
import { GameLogBars, ValuePathChart } from "./charts";

function Line({ label, value, strong, tone }: { label: React.ReactNode; value: React.ReactNode; strong?: boolean; tone?: "up" | "down" }) {
  return (
    <div className={`kv${strong ? " kv-strong" : ""}`}>
      <span>{label}</span>
      <b className={`num ${tone ?? ""}`}>{value}</b>
    </div>
  );
}

const sgn = (v: number, dp = 2) => (v === 0 ? "0.00%" : pct(v, dp));

/** A club's form model: points per game, goal difference, the run, the place in the table. */
function ClubFairValue({ v, d }: { v: TeamValuation; d: MarketDetail }) {
  const m = d.summary;
  const prem = m.mark / v.value - 1;
  const st = d.standing;
  const run = st ? (st.streak > 0 ? `unbeaten in ${st.streak}` : st.streak < 0 ? `${-st.streak} without a win` : "—") : "—";
  const place = st?.seed ? `${ordinal(st.seed)}${st.seed <= 4 ? " · Europe's top cup" : st.seed >= 18 ? " · relegation zone" : ""}` : "—";
  return (
    <div className="card intel">
      <div className="card-h">
        <h3>Fair value · club model</h3>
        <b className="num" style={{ color: "var(--series-2)" }}>${v.value.toFixed(3)}B</b>
      </div>
      <div className="card-b">
        <Line label="Base valuation" value={`$${v.base.toFixed(2)}B`} />
        <Line label={`Points · ${st?.record ?? "—"} W-D-L (${(v.winPct * 100).toFixed(0)}% of the points)`} value={sgn(v.recordAdj)} tone={v.recordAdj >= 0 ? "up" : "down"} />
        <Line label={`Goal difference · ${st ? (st.pointDiff > 0 ? "+" : "") + st.pointDiff : "—"}`} value={sgn(v.pointDiffAdj)} tone={v.pointDiffAdj >= 0 ? "up" : "down"} />
        <Line label={`Run · ${run}`} value={sgn(v.streakAdj)} tone={v.streakAdj >= 0 ? "up" : "down"} />
        <Line label={`Table · ${place}`} value={sgn(v.playoffAdj)} tone={v.playoffAdj > 0 ? "up" : v.playoffAdj < 0 ? "down" : undefined} />
        <Line label="Live result odds" value={sgn(v.liveAdj)} tone={v.liveAdj > 0 ? "up" : v.liveAdj < 0 ? "down" : undefined} />
        <Line label="Form premium (capped ±8%)" value={sgn(v.form)} strong tone={v.form >= 0 ? "up" : "down"} />
        <Line label="Mark vs fair value" value={sgn(prem)} strong tone={prem >= 0 ? "up" : "down"} />
        <div style={{ marginTop: 12 }}>
          <div className="dim" style={{ fontSize: 11.5, marginBottom: 4 }}>Fair value after each game this season</div>
          <ValuePathChart points={d.valuePath ?? []} />
        </div>
      </div>
    </div>
  );
}

/** A Spanish player's transfer value, factor by factor. */
function SoccerFairValue({ v, d }: { v: SoccerValuation; d: MarketDetail }) {
  const m = d.summary;
  const prem = m.mark / v.value - 1;
  const zPct = Math.min(100, (v.z / 1.25) * 100);
  const defensive = m.pos === "DEF" || m.pos === "GK";
  return (
    <div className="card intel">
      <div className="card-h">
        <h3>Fair value · transfer model</h3>
        <b className="num" style={{ color: "var(--series-2)" }}>${v.value.toFixed(1)}M</b>
      </div>
      <div className="card-b">
        <div className="formula num">
          <span>
            <small>Output</small>${v.base.toFixed(1)}M
          </span>
          ×
          <span>
            <small>Club</small>
            {v.clubScale.toFixed(2)}
          </span>
          ×
          <span>
            <small>Role</small>
            {v.role.toFixed(2)}
          </span>
          ×
          <span>
            <small>Age</small>
            {v.ageFactor.toFixed(2)}
          </span>
          =
          <span>
            <small>Fair value</small>${v.value.toFixed(1)}M
          </span>
        </div>
        <Line label={defensive ? "Club's goals against a game" : `Goals + ${m.pos === "FWD" ? "0.6" : "0.8"} × assists a game`} value={v.perGame.toFixed(2)} />
        <div className="zbar" aria-label={`Production score ${v.z.toFixed(2)} on a scale where 0 is replacement level and 1 is elite`}>
          <div className="zbar-track">
            <span className="zbar-fill" style={{ width: `${zPct}%` }} />
            <span className="zbar-tick" style={{ left: `${(1 / 1.25) * 100}%` }} />
          </div>
          <div className="zbar-labels">
            <span>Replacement {v.replacement}</span>
            <b className="num">z = {v.z.toFixed(2)}</b>
            <span>Elite {v.elite}</span>
          </div>
        </div>
        <Line label="Club size (club value in $B, to the power 0.7)" value={`×${v.clubScale.toFixed(2)}`} />
        <Line label={`Starts · ${(v.startsShare * 100).toFixed(0)}% of the club's games`} value={`×${v.role.toFixed(2)}`} tone={v.role < 1 ? "down" : undefined} />
        <Line label={`Age ${v.age.toFixed(0)}`} value={`×${v.ageFactor.toFixed(2)}`} tone={v.ageFactor > 1 ? "up" : v.ageFactor < 1 ? "down" : undefined} />
        <Line label={`Status · ${v.status}`} value={`×${v.availability.toFixed(2)}`} tone={v.availability < 1 ? "down" : undefined} />
        <Line label="Mark vs fair value" value={sgn(prem)} strong tone={prem >= 0 ? "up" : "down"} />
      </div>
    </div>
  );
}

function TeamFairValue({ v, d }: { v: TeamValuation; d: MarketDetail }) {
  const m = d.summary;
  const prem = m.mark / v.value - 1;
  return (
    <div className="card intel">
      <div className="card-h">
        <h3>Fair value · franchise model</h3>
        <b className="num" style={{ color: "var(--series-2)" }}>${v.value.toFixed(3)}B</b>
      </div>
      <div className="card-b">
        <Line label="Base valuation (Forbes-anchored)" value={`$${v.base.toFixed(2)}B`} />
        <Line label={`Record · ${d.standing?.record ?? "—"} (${(v.winPct * 100).toFixed(0)}%)`} value={sgn(v.recordAdj)} tone={v.recordAdj >= 0 ? "up" : "down"} />
        <Line label={`Point differential · ${d.standing ? (d.standing.pointDiff > 0 ? "+" : "") + d.standing.pointDiff : "—"}`} value={sgn(v.pointDiffAdj)} tone={v.pointDiffAdj >= 0 ? "up" : "down"} />
        <Line label={`Streak · ${d.standing ? (d.standing.streak > 0 ? `W${d.standing.streak}` : d.standing.streak < 0 ? `L${-d.standing.streak}` : "—") : "—"}`} value={sgn(v.streakAdj)} tone={v.streakAdj >= 0 ? "up" : "down"} />
        <Line label={`Playoff seed · ${d.standing?.seed && d.standing.seed <= 7 ? `#${d.standing.seed}` : "out"}`} value={sgn(v.playoffAdj)} tone={v.playoffAdj > 0 ? "up" : undefined} />
        <Line label="Live win probability" value={sgn(v.liveAdj)} tone={v.liveAdj > 0 ? "up" : v.liveAdj < 0 ? "down" : undefined} />
        <Line label="Form premium (capped ±8%)" value={sgn(v.form)} strong tone={v.form >= 0 ? "up" : "down"} />
        <Line label="Mark vs fair value" value={sgn(prem)} strong tone={prem >= 0 ? "up" : "down"} />
        <div style={{ marginTop: 12 }}>
          <div className="dim" style={{ fontSize: 11.5, marginBottom: 4 }}>Fair value after each game this season</div>
          <ValuePathChart points={d.valuePath ?? []} />
        </div>
      </div>
    </div>
  );
}

function PlayerFairValue({ v, d }: { v: PlayerValuation; d: MarketDetail }) {
  const m = d.summary;
  const prem = m.mark / v.value - 1;
  const zPct = Math.min(100, (v.z / 1.25) * 100);
  return (
    <div className="card intel">
      <div className="card-h">
        <h3>Fair value · player model</h3>
        <b className="num" style={{ color: "var(--series-2)" }}>${v.value.toFixed(1)}M</b>
      </div>
      <div className="card-b">
        <div className="formula num">
          <span>
            <small>Market APY</small>${v.apy.toFixed(1)}M
          </span>
          ×
          <span>
            <small>Prime years</small>
            {v.effYears.toFixed(2)}
          </span>
          ×
          <span>
            <small>Availability</small>
            {v.availability.toFixed(2)}
          </span>
          =
          <span>
            <small>Fair value</small>${v.value.toFixed(1)}M
          </span>
        </div>
        <Line label="Fantasy pts/game · season" value={v.ppgSeason.toFixed(1)} />
        <Line label="Fantasy pts/game · last 5" value={v.ppgLast5.toFixed(1)} tone={v.ppgLast5 > v.ppgSeason ? "up" : v.ppgLast5 < v.ppgSeason ? "down" : undefined} />
        <Line label="Blended (60/40, shrunk to median)" value={v.ppgBlend.toFixed(1)} />
        <div className="zbar" aria-label={`Production score ${v.z.toFixed(2)} on a scale where 0 is replacement level and 1 is elite`}>
          <div className="zbar-track">
            <span className="zbar-fill" style={{ width: `${zPct}%` }} />
            <span className="zbar-tick" style={{ left: `${(1 / 1.25) * 100}%` }} />
          </div>
          <div className="zbar-labels">
            <span>Replacement {v.replacement}</span>
            <b className="num">z = {v.z.toFixed(2)}</b>
            <span>Elite {v.elite}</span>
          </div>
        </div>
        <Line label={`Age ${v.age.toFixed(0)} → discounted prime years`} value={v.effYears.toFixed(2)} />
        <Line label={`Status · ${v.status}`} value={`×${v.availability.toFixed(2)}`} tone={v.availability < 1 ? "down" : undefined} />
        <Line label="Mark vs fair value" value={sgn(prem)} strong tone={prem >= 0 ? "up" : "down"} />
        {d.player && (
          <div style={{ marginTop: 12 }}>
            <div className="dim" style={{ fontSize: 11.5, marginBottom: 4 }}>Fantasy points, last {Math.min(5, d.player.gameLog.length)} games</div>
            <GameLogBars games={d.player.gameLog} replacement={v.replacement} elite={v.elite} />
          </div>
        )}
      </div>
    </div>
  );
}

export function FundingAnatomy({ d, market }: { d: MarketDetail; market: MarketSummary }) {
  const l = d.fundingLegs;
  const dp = market.kind === "team" ? 3 : 2;
  const longsPay = l.rate >= 0;
  const capped = Math.abs(l.raw) > l.cap;
  const hours = l.intervalSecs / 3600;
  const px = (v: number) => (v > 0 ? v.toFixed(dp + 1) : "—");
  return (
    <div className="card intel">
      <div className="card-h">
        <h3>Funding anatomy</h3>
        <span className="muted num" style={{ fontSize: 12 }}>
          every {intervalLabel(l.intervalSecs)} · next in {countdown(market.funding.nextTs)}
        </span>
      </div>
      <div className="card-b">
        <div className="fund-headline">
          <b className={`num ${longsPay ? "down" : "up"}`}>{rate(l.rate)}</b>
          <span>
            {longsPay ? "Longs pay shorts" : "Shorts pay longs"} · {pct(annualized(l.rate, l.intervalSecs), 1)} annualised
            {capped && <span className="pill warn" style={{ marginLeft: 6 }}>at cap</span>}
          </span>
        </div>

        <div className="fund-block">
          <div className="fund-formula">
            Oracle <b>P</b> = w<sub>I</sub>·I + (1 − w<sub>I</sub>)·E
          </div>
          <Line label="I · book mid, 5-minute EMA" value={px(l.internal)} />
          <Line
            label={
              market.league === "spain"
                ? market.kind === "team"
                  ? "E · fair value (base value, points, table, odds)"
                  : "E · fair value (goals, club, starts, age, fitness)"
                : market.kind === "team"
                  ? "E · fair value (Forbes base, record, odds)"
                  : "E · fair value (box scores, salary, health)"
            }
            value={px(l.external)}
          />
          <div className="kv">
            <span>w<sub>I</sub> · weight on the book</span>
            <b className="num">{(l.wInternal * 100).toFixed(0)}%</b>
          </div>
          <div className="fund-weight" aria-hidden="true">
            <span style={{ width: `${l.wInternal * 100}%` }} />
          </div>
          <p className="fund-note">{compactUsd(l.depthUsd)} two-sided within 200 bps of the mid. Deeper books earn more weight (5% to 95%); depth counts once it has stood, and pulled orders lose it at once.</p>
          <Line label="Oracle P" value={px(l.oracle)} strong />
        </div>

        <div className="fund-block">
          <div className="fund-formula">
            F = {l.scale} × [P̄ + clamp(r − P̄, ±0.05%)] × {hours === 1 ? "1h" : `${hours}h`}/8h
          </div>
          <Line label="P̄ · impact premium over the oracle, avg" value={sgn(l.premiumAvg, 4)} tone={l.premiumAvg > 0 ? "down" : l.premiumAvg < 0 ? "up" : undefined} />
          <Line label="r · interest, per 8h" value={sgn(l.interest, 3)} />
          <Line label="clamp(r − P̄, ±0.05%)" value={sgn(l.clampTerm, 4)} />
          <Line label="8-hour rate" value={sgn(l.funding8h, 4)} />
          <Line label={`This ${intervalLabel(l.intervalSecs)}, × ${l.scale} × ${hours}/8`} value={rate(l.rate)} strong tone={longsPay ? "down" : "up"} />
          <p className="fund-note">Capped at ±{pct(l.cap, 0, false)} per {intervalLabel(l.intervalSecs)}. Kept gentle: a hard pull to the outside reference would charge traders for what the market found first.</p>
        </div>

        {d.fundingHistory.length > 0 && (
          <div className="fund-history">
            {d.fundingHistory.slice(0, 12).map((e) => (
              <span key={e.ts} title={`${new Date(e.ts * 1000).toLocaleString()} · ${rate(e.legs.rate)}`} className={`num ${e.legs.rate >= 0 ? "down" : "up"}`}>
                {rate(e.legs.rate)}
              </span>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

function GameCard({ d, market }: { d: MarketDetail; market: MarketSummary }) {
  const teams = useAtomValue(leagueTeamsAtom);
  const league = useAtomValue(leagueAtom);
  const openStats = useSetAtom(advancedStatsAtom);
  const g = d.nextGame ?? d.lastGame;
  const p = d.player;
  return (
    <div className="card intel">
      <div className="card-h">
        <h3>{p ? "Player file" : "Matchup"}</h3>
        <button className="card-link" onClick={() => openStats(market.symbol)}>
          Advanced stats
        </button>
        {g && g.state === "in" && <span className="pill live">Live</span>}
      </div>
      <div className="card-b" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        {p && (
          <div className="ident" style={{ alignItems: "flex-start" }}>
            <PlayerMark name={p.name} team={p.team} src={p.headshot} size={56} league={market.league} />
            <div className="ident-text" style={{ gap: 2 }}>
              <b style={{ fontSize: 15 }}>
                {p.name} <StatusPill status={market.status} />
              </b>
              <small>
                #{p.jersey} · {p.pos}{p.slot && p.slot !== p.pos ? ` (${p.slot})` : ""} · {teams[p.team]?.team.name ?? p.team}{p.age ? ` · age ${p.age}` : ""}
              </small>
              {p.injuryNote && <small style={{ color: "var(--warn)", whiteSpace: "normal" }}>{p.injuryNote}</small>}
            </div>
          </div>
        )}
        {p?.news && <p className="news">{p.news}</p>}
        {p && p.statLabels.length > 0 && (
          <div className="statline">
            {p.statLabels.slice(0, 10).map((l, i) => (
              <span key={`${l}-${i}`}>
                <small>{l}</small>
                <b className="num">{p.statValues[i] ?? "—"}</b>
              </span>
            ))}
          </div>
        )}
        {g ? (
          <a className="matchup" href={href("games")}>
            {(league === "spain" ? [g.home, g.away] : [g.away, g.home]).map((s, i) => {
              const prob = g.polymarket ? (s === g.home ? g.polymarket.homeProb : g.polymarket.awayProb) : null;
              return (
                <span key={s.abbr} className="matchup-team">
                  <TeamMark abbr={s.abbr} size={34} league={league} />
                  <b>{teams[s.abbr]?.team.short ?? s.abbr}</b>
                  <small className="num">{s.record ?? teams[s.abbr]?.record ?? ""}</small>
                  {g.state !== "pre" && <span className="num matchup-score">{s.score ?? 0}</span>}
                  {prob !== null && (
                    <span className="num matchup-odds" title="Polymarket win probability">
                      {(prob * 100).toFixed(0)}%
                    </span>
                  )}
                  {i === 0 && <span className="dim matchup-at">{league === "spain" ? "v" : "@"}</span>}
                </span>
              );
            })}
            <span className="matchup-meta">
              <b>{g.state === "pre" ? kickoff(g.ts) : g.shortDetail}</b>
              <small>
                {[g.polymarket ? `Polymarket · ${compactUsd(g.polymarket.volume)} vol` : null, g.spreadText, g.overUnder ? `O/U ${g.overUnder}` : null, g.tv].filter(Boolean).join(" · ")}
              </small>
              {g.situation && <small>{g.situation}</small>}
            </span>
          </a>
        ) : (
          <span className="dim">No game on the schedule.</span>
        )}
        {!p && d.roster.length > 0 && (
          <div>
            <div className="dim" style={{ fontSize: 11.5, marginBottom: 6 }}>Tradable players {d.summary.league === "spain" ? "at this club" : "on this team"}</div>
            <div className="roster">
              {d.roster.map((r) => (
                <a key={r.symbol} href={href("trade", r.symbol)} className="roster-item">
                  <PlayerMark name={r.name} team={d.summary.team} src={r.image} size={26} league={d.summary.league} />
                  <span className="roster-text">
                    <b>{r.name}</b>
                    <small className="num">{r.pos} · ${r.mark.toFixed(1)}M</small>
                  </span>
                </a>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

export function MarketIntel({ d }: { d: MarketDetail | null; market: MarketSummary }) {
  if (!d) {
    return (
      <div className="intel-grid">
        {[0, 1, 2].map((i) => (
          <div key={i} className="card intel" style={{ padding: 16, display: "flex", flexDirection: "column", gap: 10 }}>
            <div className="skeleton" style={{ height: 14, width: "40%" }} />
            <div className="skeleton" style={{ height: 120 }} />
          </div>
        ))}
      </div>
    );
  }
  const market = d.summary;
  const v = d.valuation;
  return (
    <div className="intel-grid">
      {v && market.kind === "team" ? (
        market.league === "spain" ? <ClubFairValue v={v as TeamValuation} d={d} /> : <TeamFairValue v={v as TeamValuation} d={d} />
      ) : v ? (
        market.league === "spain" ? <SoccerFairValue v={v as SoccerValuation} d={d} /> : <PlayerFairValue v={v as PlayerValuation} d={d} />
      ) : (
        <div className="card intel" />
      )}
      <FundingAnatomy d={d} market={market} />
      <GameCard d={d} market={market} />
    </div>
  );
}
