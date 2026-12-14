import { useAtomValue } from "jotai";
import { useState, type ReactNode } from "react";
import type { MarketSummary } from "../api/types";
import { badgeInk, initialsOf, pct, tone } from "../lib/format";
import { allTeamsAtom, photosAtom } from "../state/atoms";

type LeagueName = "pro" | "college" | "spain";
/** A team code means a different team in each league ("MIA" is a pro team and a school). */
function useTeamsFor(league?: LeagueName) {
  return useAtomValue(allTeamsAtom)[league ?? "pro"];
}

const ESPN_IMAGES = "https://a.espncdn.com/";

/** ESPN pictures come from the exchange's own image cache (/img/…), never from ESPN. */
export function imageUrl(src?: string): string | undefined {
  return src?.startsWith(ESPN_IMAGES) ? `/img/${src.slice(ESPN_IMAGES.length)}` : src;
}

/** A picture, or — when there's none (many college players have no headshot) — the badge
 *  look: `text` on the team's colour, the same as with pictures off. */
export function Avatar({ src, label, size = 32, team = false, text, fill, ink }: { src?: string; label: string; size?: number; team?: boolean; text?: string; fill?: string; ink?: string }) {
  const [failed, setFailed] = useState(false);
  const showPicture = src && !failed;
  return (
    <span
      className={`avatar${team ? " team" : ""}`}
      style={{ width: size, height: size, ...(!showPicture && fill ? { background: fill, color: ink } : null) }}
      aria-hidden="true"
    >
      {showPicture ? (
        <img src={imageUrl(src)} alt="" loading="lazy" decoding="async" onError={() => setFailed(true)} />
      ) : (
        <span className="initials" style={{ fontSize: Math.max(12, Math.round(size * (team ? 0.3 : 0.36))), ...(ink ? { color: ink } : null) }}>
          {text ?? initialsOf(label)}
        </span>
      )}
    </span>
  );
}

/** A team as a colour badge with its abbreviation — the default look. */
export function TeamBadge({ abbr, size = 24, league }: { abbr: string; size?: number; league?: LeagueName }) {
  const teams = useTeamsFor(league);
  const t = teams[abbr]?.team;
  const bg = t?.color ?? "var(--surface-3)";
  return (
    <span
      className="team-badge"
      style={{ background: bg, color: badgeInk(t?.color, t?.altColor), height: size, minWidth: Math.round(size * 1.55), fontSize: Math.max(10, Math.round(size * 0.46)) }}
      aria-hidden="true"
    >
      {abbr}
    </span>
  );
}

/** Team mark: logo when photos are on, abbreviation badge otherwise. */
export function TeamMark({ abbr, size = 32, league }: { abbr: string; size?: number; league?: LeagueName }) {
  const photos = useAtomValue(photosAtom);
  const teams = useTeamsFor(league);
  const t = teams[abbr]?.team;
  if (photos) return <Avatar src={t?.logo} label={abbr} size={size} team text={abbr} fill={t?.color} ink={badgeInk(t?.color, t?.altColor)} />;
  return <TeamBadge abbr={abbr} size={Math.round(size * 0.72)} league={league} />;
}

/** A team in a dropdown list: its logo when photos are on, else a dot of its colour
 *  (the option already names the team). */
export function TeamOptionMark({ abbr, league }: { abbr: string; league?: LeagueName }) {
  const photos = useAtomValue(photosAtom);
  const t = useTeamsFor(league)[abbr]?.team;
  if (photos && t?.logo) return <Avatar src={t.logo} label={abbr} size={22} team text="" fill={t.color} />;
  return <span className="dd__swatch" style={{ background: t?.color ?? "var(--surface-3)" }} aria-hidden="true" />;
}

/** Player mark: headshot when photos are on, initials in team colours otherwise (and when
 *  there's no headshot). */
export function PlayerMark({ name, team, src, size = 32, league }: { name: string; team: string; src?: string; size?: number; league?: LeagueName }) {
  const photos = useAtomValue(photosAtom);
  const teams = useTeamsFor(league);
  const t = teams[team]?.team;
  const initials = initialsOf(name);
  if (photos) return <Avatar src={src} label={name} size={size} text={initials} fill={t?.color} ink={badgeInk(t?.color, t?.altColor)} />;
  return (
    <span
      className="player-mark"
      style={{ width: size, height: size, fontSize: Math.max(10, Math.round(size * 0.36)), background: t?.color ?? "var(--surface-3)", color: badgeInk(t?.color, t?.altColor) }}
      aria-hidden="true"
    >
      {initials}
    </span>
  );
}

export function MarketIdent({ m, size = 32, sub }: { m: Pick<MarketSummary, "kind" | "image" | "name" | "symbol" | "team" | "pos" | "league">; size?: number; sub?: ReactNode }) {
  return (
    <span className="ident">
      <span className="ident-mark" style={{ width: m.kind === "team" ? Math.round(size * 1.15) : size }}>
        {m.kind === "team" ? <TeamMark abbr={m.team || m.symbol} size={size} league={m.league} /> : <PlayerMark name={m.name} team={m.team} src={m.image} size={size} league={m.league} />}
      </span>
      <span className="ident-text">
        <b>{m.name}</b>
        <small>{sub ?? (m.kind === "team" ? `${m.symbol} · ${m.league === "spain" ? "Club" : "Franchise"}` : `${m.symbol} · ${m.pos} · ${m.team}`)}</small>
      </span>
    </span>
  );
}

/** direction of a percentage as it will be displayed (rounds to dp first) */
const pctTone = (v: number, dp: number) => tone(parseFloat((v * 100).toFixed(dp)));

export function Change({ v, dp = 2 }: { v: number; dp?: number }) {
  return <span className={`num ${pctTone(v, dp)}`}>{pct(v, dp)}</span>;
}

const STATUS_SHORT: Record<string, string> = { Questionable: "Questionable", Doubtful: "Doubtful", Out: "Out", "Injured Reserve": "IR", Suspended: "Suspended" };

/** Injury designation tag; nothing for active players. */
export function StatusPill({ status, short = false }: { status: string; short?: boolean }) {
  if (!status || status === "Active") return null;
  const severe = status === "Out" || status === "Injured Reserve" || status === "Suspended";
  const label = short ? ({ Questionable: "Q", Doubtful: "D", Out: "Out", "Injured Reserve": "IR", Suspended: "Susp." } as Record<string, string>)[status] ?? status : STATUS_SHORT[status] ?? status;
  return (
    <span className={`pill ${severe ? "crit" : "warn"}`} title={status}>
      {label}
    </span>
  );
}

/** Tiny trend line. Single series, so no legend; colour encodes the 24h direction. */
export function Sparkline({ data, width = 96, height = 28 }: { data: number[] | undefined; width?: number; height?: number }) {
  if (!data || data.length < 2) return <span className="dim" style={{ display: "inline-block", width, height }} />;
  const min = Math.min(...data);
  const max = Math.max(...data);
  const span = max - min || max * 0.001 || 1;
  const pts = data.map((v, i) => `${((i / (data.length - 1)) * (width - 2) + 1).toFixed(1)},${(height - 2 - ((v - min) / span) * (height - 4)).toFixed(1)}`);
  const t = tone(data[data.length - 1] - data[0]);
  const color = t === "up" ? "var(--up)" : t === "down" ? "var(--down)" : "var(--text-3)";
  return (
    <svg width={width} height={height} viewBox={`0 0 ${width} ${height}`} aria-hidden="true" style={{ display: "block" }}>
      <polyline points={pts.join(" ")} fill="none" stroke={color} strokeWidth={1.5} strokeLinejoin="round" strokeLinecap="round" />
    </svg>
  );
}

export function Empty({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty">
      <b>{title}</b>
      {children && <div>{children}</div>}
      {action && <div style={{ marginTop: 12 }}>{action}</div>}
    </div>
  );
}

export function Skeleton({ h = 14, w = "100%" }: { h?: number; w?: number | string }) {
  return <div className="skeleton" style={{ height: h, width: w }} />;
}

export function BrandMark({ size = 28 }: { size?: number }) {
  return (
    <svg className="brand-mark" width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <path fill="var(--accent)" d="M2.5 21.5V12a9.5 9.5 0 0 1 19 0v9.5h-6V12a3.5 3.5 0 0 0-7 0v9.5z" />
    </svg>
  );
}

export const DIVISIONS: { name: string; teams: string[] }[] = [
  { name: "AFC East", teams: ["BUF", "MIA", "NE", "NYJ"] },
  { name: "AFC North", teams: ["BAL", "CIN", "CLE", "PIT"] },
  { name: "AFC South", teams: ["HOU", "IND", "JAX", "TEN"] },
  { name: "AFC West", teams: ["DEN", "KC", "LV", "LAC"] },
  { name: "NFC East", teams: ["DAL", "NYG", "PHI", "WSH"] },
  { name: "NFC North", teams: ["CHI", "DET", "GB", "MIN"] },
  { name: "NFC South", teams: ["ATL", "CAR", "NO", "TB"] },
  { name: "NFC West", teams: ["ARI", "LAR", "SF", "SEA"] },
];

/** A section heading in the landing page's voice: the name, then a grey run-on line. */
export function SectionHead({ title, note, action }: { title: string; note?: string; action?: ReactNode }) {
  return (
    <div className="dash-sh">
      <h2>
        {title}
        {note && <span> {note}</span>}
      </h2>
      {action}
    </div>
  );
}
