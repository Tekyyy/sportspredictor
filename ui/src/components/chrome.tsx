import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { api } from "../api/client";
import type { Me } from "../api/types";
import { compactUsd, price, signedUsd, timeAgo, tone, usd } from "../lib/format";
import {
  adminOpenAtom,
  authModalAtom,
  connectionAtom,
  href,
  marketsMetaAtom,
  meAtom,
  photosAtom,
  routeAtom,
  toastsAtom,
  tokenAtom,
  type Page,
} from "../state/atoms";
import { useTheme, useToast } from "../state/live";
import { ProSwitch } from "../simple/ProSwitch";
import { LEAGUE_NAME, LEAGUE_SHORT, LEAGUES, proHref } from "../simple/route";
import { BrandMark } from "./common";
import { BoardIcon, CloseIcon, GamesIcon, LeadersIcon, MoonIcon, PlayersIcon, PortfolioIcon, SunIcon, TeamsIcon, TradeIcon } from "./icons";

const NAV: { page: Page; label: string; short: string; Icon: (p: { className?: string }) => React.ReactElement }[] = [
  { page: "dashboard", label: "Dashboard", short: "Board", Icon: BoardIcon },
  { page: "trade", label: "Trade", short: "Trade", Icon: TradeIcon },
  { page: "portfolio", label: "Portfolio", short: "Portfolio", Icon: PortfolioIcon },
  { page: "games", label: "Games", short: "Games", Icon: GamesIcon },
  { page: "players", label: "Players", short: "Players", Icon: PlayersIcon },
  { page: "franchises", label: "Franchises", short: "Teams", Icon: TeamsIcon },
  { page: "leaders", label: "Leaderboard", short: "Leaders", Icon: LeadersIcon },
];

/** Pro's league switch: a narrow rail down the left with the short names (a strip under the top bar on phones). */
export function LeagueRail() {
  const route = useAtomValue(routeAtom);
  return (
    <nav className="league-rail" aria-label="League">
      {LEAGUES.map((l) => (
        <a key={l} href={proHref(l === "college" && route.page === "franchises" ? "dashboard" : route.page, null, l)} aria-current={route.league === l ? "true" : undefined} title={LEAGUE_NAME[l]}>
          {LEAGUE_SHORT[l]}
        </a>
      ))}
    </nav>
  );
}

export function TopBar() {
  const route = useAtomValue(routeAtom);
  const me = useAtomValue(meAtom);
  const conn = useAtomValue(connectionAtom);
  const meta = useAtomValue(marketsMetaAtom);
  const setAuth = useSetAtom(authModalAtom);
  const setAdmin = useSetAtom(adminOpenAtom);
  const [token, setToken] = useAtom(tokenAtom);
  const [theme, setTheme] = useTheme();
  const [photos, setPhotos] = useAtom(photosAtom);
  const togglePhotos = () => {
    const next = !photos;
    setPhotos(next);
    try {
      localStorage.setItem("gridiron.photos", next ? "1" : "0");
    } catch {
      /* preference just won't persist */
    }
  };
  const [menu, setMenu] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!menu) return;
    const close = (e: MouseEvent) => {
      if (!menuRef.current?.contains(e.target as Node)) setMenu(false);
    };
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setMenu(false);
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("mousedown", close);
      document.removeEventListener("keydown", esc);
    };
  }, [menu]);

  const signOut = async () => {
    setMenu(false);
    await api("/api/logout", {}).catch(() => undefined);
    setToken(null);
  };

  // college has no franchise pages; in La Liga they are the clubs
  const nav = NAV.filter((n) => !(route.league === "college" && n.page === "franchises")).map((n) => (route.league === "spain" && n.page === "franchises" ? { ...n, label: "Clubs", short: "Clubs" } : n));
  const feedLabel = meta.feed ? `${meta.feed.source === "espn" ? "Live game data" : "Cached game data"} · Week ${meta.feed.week}` : "Connecting";

  return (
    <header className="topbar">
      <a className="brand" href={href("dashboard")} aria-label="Franchise home">
        <BrandMark />
        <span className="brand-name">Franchise</span>
      </a>
      <nav className="nav" aria-label="Main" style={{ gridTemplateColumns: `repeat(${nav.length}, 1fr)` }}>
        {nav.map((n) => (
          <a key={n.page} href={href(n.page)} aria-current={route.page === n.page ? "page" : undefined}>
            <n.Icon className="icon nav-icon" />
            <span className="nav-full">{n.label}</span>
            <span className="nav-short">{n.short}</span>
          </a>
        ))}
      </nav>
      <div className="topbar-right">
        <span className="conn" data-state={conn} title={meta.feed ? `Scores updated ${timeAgo(meta.feed.scoresTs)}` : undefined}>
          <i />
          <span>{conn === "offline" ? "Reconnecting…" : feedLabel}</span>
        </span>
        <ProSwitch />
        <button
          className={`btn btn-ghost btn-sm photos-toggle${photos ? " on" : ""}`}
          onClick={togglePhotos}
          aria-pressed={photos}
          title={photos ? "Showing team logos and player photos — switch to badges" : "Showing badges — switch to team logos and player photos"}
        >
          <span className="photos-switch" aria-hidden="true"><i /></span>
          <span className="photos-label">Logos &amp; photos</span>
        </button>
        <button
          className="btn btn-ghost icon-btn"
          onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
          aria-label={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
          title={theme === "dark" ? "Light theme" : "Dark theme"}
        >
          {theme === "dark" ? <SunIcon /> : <MoonIcon />}
        </button>
        {token && me ? (
          <>
            <a className="equity-chip" href={href("portfolio")} title="Your portfolio">
              <b className="num">{usd(me.equity)}</b>
              <small className={`num ${tone(parseFloat(me.pnl))}`}>{signedUsd(me.pnl)} all-time</small>
            </a>
            <div ref={menuRef} style={{ position: "relative" }}>
              <button className="btn btn-sm" onClick={() => setMenu((v) => !v)} aria-expanded={menu} aria-haspopup="menu">
                {me.account.username} ▾
              </button>
              {menu && (
                <div className="card" role="menu" style={{ position: "absolute", right: 0, top: 34, width: 220, padding: 6, zIndex: 50 }}>
                  <div style={{ padding: "8px 10px", color: "var(--text-2)", fontSize: 12 }}>
                    Free collateral <b className="num" style={{ color: "var(--text-1)" }}>{compactUsd(me.freeCollateral)}</b>
                  </div>
                  {me.account.isAdmin && (
                    <button className="btn btn-ghost" role="menuitem" style={{ width: "100%", justifyContent: "flex-start" }} onClick={() => { setMenu(false); setAdmin(true); }}>
                      Open admin console
                    </button>
                  )}
                  <a className="btn btn-ghost" role="menuitem" href="/developers/#keys" style={{ width: "100%", justifyContent: "flex-start" }} onClick={() => setMenu(false)}>
                    API keys and docs
                  </a>
                  <button className="btn btn-ghost" role="menuitem" style={{ width: "100%", justifyContent: "flex-start" }} onClick={signOut}>
                    Sign out
                  </button>
                </div>
              )}
            </div>
          </>
        ) : (
          <>
            <button className="btn btn-primary btn-sm" onClick={() => setAuth("waitlist")}>
              <span className="nav-full">Join the waitlist</span>
              <span className="nav-short">Waitlist</span>
            </button>
          </>
        )}
      </div>
    </header>
  );
}

export function AuthModal() {
  const [mode, setMode] = useAtom(authModalAtom);
  const setToken = useSetAtom(tokenAtom);
  const setMe = useSetAtom(meAtom);
  const toast = useToast();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [touched, setTouched] = useState<{ u?: boolean; p?: boolean }>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const first = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (mode) {
      setError(null);
      setTouched({});
      setTimeout(() => first.current?.focus(), 30);
    }
  }, [mode]);

  useEffect(() => {
    if (!mode) return;
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setMode(null);
    document.addEventListener("keydown", esc);
    return () => document.removeEventListener("keydown", esc);
  }, [mode, setMode]);

  if (!mode) return null;
  if (mode === "waitlist") return <WaitlistDialog onClose={() => setMode(null)} />;
  const register = mode === "register";
  const uErr = touched.u && !/^[A-Za-z0-9_]{3,20}$/.test(username.trim()) ? "Use 3–20 letters, numbers or underscores." : null;
  const pErr = touched.p && password.length < 6 ? "Use at least 6 characters." : null;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setTouched({ u: true, p: true });
    if (!/^[A-Za-z0-9_]{3,20}$/.test(username.trim()) || password.length < 6) return;
    setBusy(true);
    setError(null);
    try {
      const r = await api<{ token: string; me: Me }>(register ? "/api/register" : "/api/login", { username: username.trim(), password });
      setToken(r.token);
      setMe(r.me);
      setMode(null);
      setPassword("");
      toast({ title: register ? "Account funded" : "Welcome back", body: register ? "You have $100,000 of play money. Pick a market to start." : undefined, tone: "up" });
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && setMode(null)}>
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby="auth-title">
        <div className="modal-h">
          <h2 id="auth-title">{register ? "Open an account" : "Sign in"}</h2>
          <p>{register ? "Start with $100,000 of play money. Trade franchises and players with up to 10× leverage." : "Pick up where you left off."}</p>
        </div>
        <form className="modal-b" onSubmit={submit} noValidate>
          <label className="field">
            <span>Username</span>
            <div className={`input${uErr ? " error" : ""}`}>
              <input ref={first} aria-label="Username" value={username} autoComplete="username" onChange={(e) => setUsername(e.target.value)} onBlur={() => setTouched((t) => ({ ...t, u: true }))} />
            </div>
            {uErr && <span className="field-error">{uErr}</span>}
          </label>
          <label className="field">
            <span>Password</span>
            <div className={`input${pErr ? " error" : ""}`}>
              <input type="password" aria-label="Password" value={password} autoComplete={register ? "new-password" : "current-password"} onChange={(e) => setPassword(e.target.value)} onBlur={() => setTouched((t) => ({ ...t, p: true }))} />
            </div>
            {pErr && <span className="field-error">{pErr}</span>}
          </label>
          {error && (
            <div className="notice" role="alert">
              {error}
            </div>
          )}
          <button className="btn btn-primary btn-lg" type="submit" disabled={busy}>
            {busy ? "One moment…" : register ? "Create account" : "Sign in"}
          </button>
          <button type="button" className="card-link" style={{ alignSelf: "center" }} onClick={() => setMode(register ? "login" : "waitlist")}>
            {register ? "Already have an account? Sign in" : "New here? Join the waitlist"}
          </button>
        </form>
      </div>
    </div>
  );
}

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

/** Accounts are by invitation for now: an email for the list, nothing else. */
function WaitlistDialog({ onClose }: { onClose: () => void }) {
  const [email, setEmail] = useState("");
  const [touched, setTouched] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<{ email: string; already: boolean } | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const doneBtn = useRef<HTMLButtonElement>(null);
  // the parent passes a new function on each render; the focus is set once, on open
  const close = useRef(onClose);
  close.current = onClose;

  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null;
    const t = setTimeout(() => field.current?.focus(), 30);
    const esc = (e: KeyboardEvent) => e.key === "Escape" && close.current();
    document.addEventListener("keydown", esc);
    return () => {
      clearTimeout(t);
      document.removeEventListener("keydown", esc);
      opener?.focus?.();
    };
  }, []);
  useEffect(() => {
    if (done) doneBtn.current?.focus();
  }, [done]);

  const bad = touched && !EMAIL.test(email.trim()) ? "Write an email address with an @, like name@example.com." : null;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setTouched(true);
    if (!EMAIL.test(email.trim())) return field.current?.focus();
    setBusy(true);
    setError(null);
    try {
      const r = await api<{ already: boolean }>("/api/waitlist", { email: email.trim(), from: "app" });
      setDone({ email: email.trim(), already: r.already });
    } catch (err) {
      const msg = (err as Error).message;
      setError(msg.charAt(0).toUpperCase() + msg.slice(1));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby="wl-title">
        {done ? (
          <>
            <div className="modal-h">
              <h2 id="wl-title">{done.already ? "You're already on the list" : "You're on the waitlist"}</h2>
              <p>We'll email {done.email} once when your invitation is ready. Every account starts with $100,000 in play money.</p>
            </div>
            <div className="modal-b">
              <button ref={doneBtn} className="btn btn-primary btn-lg" type="button" onClick={onClose}>
                Back to the markets
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="modal-h">
              <h2 id="wl-title">Join the waitlist</h2>
              <p>Accounts open by invitation. Leave your email and we'll send yours when a place opens. Until then the markets, prices and stats are open to look around.</p>
            </div>
            <form className="modal-b" onSubmit={submit} noValidate>
              <label className="field">
                <span>Email</span>
                <div className={`input${bad ? " error" : ""}`}>
                  <input
                    ref={field}
                    type="email"
                    inputMode="email"
                    autoComplete="email"
                    value={email}
                    aria-invalid={bad ? true : undefined}
                    aria-describedby={bad ? "wl-email-err" : undefined}
                    onChange={(e) => setEmail(e.target.value)}
                    onBlur={() => email && setTouched(true)}
                  />
                </div>
                {bad && <span className="field-error" id="wl-email-err">{bad}</span>}
              </label>
              {error && (
                <div className="notice" role="alert">
                  {error}
                </div>
              )}
              <button className="btn btn-primary btn-lg" type="submit" disabled={busy}>
                {busy ? "One moment…" : "Join the waitlist"}
              </button>
            </form>
          </>
        )}
      </div>
    </div>
  );
}

export function Toasts() {
  const toasts = useAtomValue(toastsAtom);
  return (
    <div className="toasts" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className="toast" data-tone={t.tone ?? "info"}>
          <span className="bar" />
          <div>
            <b>{t.title}</b>
            {t.body && <p>{t.body}</p>}
          </div>
        </div>
      ))}
    </div>
  );
}

interface AdminState {
  mm: boolean;
  sim: boolean;
  registration: boolean;
  insurance: string;
  house: string;
  ledgerTotal: string;
  totalDeposits: string;
  markets: number;
  waitlist?: number;
  accounts: { username: string; equity: string; isAdmin: boolean; positions: number }[];
}

/** GET /api/admin/desk: the protocol's market maker at a glance */
interface DeskView {
  config: {
    capital: string | null;
    leverage: number;
    marketShare: number;
    quoteTtlMs: number;
    teamsOnBook: boolean;
    promoteVolume: number;
    promoteTraders: number;
    demoteVolume: number;
    curveMovePlayer: number;
    curveMoveTeam: number;
    repegOnModel: boolean;
  };
  capital: number;
  equity: number;
  grossCap: number;
  gross: number;
  utilization: number;
  venues: { book: number; rfq: number };
  curves: number;
  bookShare: number;
  liveQuotes: number;
  stats: { quotes: number; accepted: number; rfqFills: number; rfqVolume: number; repegs: number; repegPnl: number };
  hitRatio: number;
  positions: { market: string; size: string; notional: number; venue: string; curvePrice: number | null; peg: number; depth: number }[];
  crowd: boolean;
}

/** a curve's depth in contracts: 3,970 → 4K, 39,699,748 → 39.7M */
const compactCount = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });

/** The desk: its capital, limits, venues and quotes, the capital setting and a per-market pin. */
function DeskAdmin() {
  const [d, setD] = useState<DeskView | null>(null);
  const [capital, setCapital] = useState("");
  const [pinSym, setPinSym] = useState("");
  const [pinTo, setPinTo] = useState<"rfq" | "book" | "auto">("book");
  const toast = useToast();
  const load = () => api<DeskView>("/api/admin/desk").then(setD).catch(() => setD(null));
  useEffect(() => {
    load();
    const id = window.setInterval(load, 5000);
    return () => window.clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const setCap = async (v: string | null) => {
    try {
      setD(await api<DeskView>("/api/admin/desk", { capital: v }));
      setCapital("");
      toast({ title: v === null ? "The desk now sizes from all the house's equity" : `The desk now quotes from ${usd(v, 0)}`, tone: "up" });
    } catch (e) {
      toast({ title: "Couldn't change the capital", body: (e as Error).message, tone: "down" });
    }
  };
  const pin = async () => {
    try {
      const r = await api<{ market: string; venue: string; pinned: string | null }>("/api/admin/venue", { market: pinSym, venue: pinTo });
      toast({ title: `${r.market} trades ${r.venue === "rfq" ? "by quote" : "on the order book"}`, body: r.pinned ? "Pinned until you set it back to the rule." : "Back to the rule.", tone: "up" });
      setPinSym("");
      load();
    } catch (e) {
      toast({ title: "Couldn't move that market", body: (e as Error).message, tone: "down" });
    }
  };
  if (!d) return null;
  return (
    <section style={{ display: "flex", flexDirection: "column", gap: 12 }} aria-label="The desk">
      <h3 style={{ margin: 0, fontSize: 16, fontWeight: 500 }}>The desk</h3>
      <div className="stats-row" style={{ gridTemplateColumns: "1fr 1fr" }}>
        <div className="card stat"><span>Capital</span><b>{compactUsd(d.capital)}</b><small>{d.config.capital === null ? "All the house's equity" : `Set to ${usd(d.config.capital, 0)}`}</small></div>
        <div className="card stat"><span>Inventory</span><b>{compactUsd(d.gross)}</b><small>{(d.utilization * 100).toFixed(0)}% of {compactUsd(d.grossCap)} ({d.config.leverage}× capital)</small></div>
        <div className="card stat"><span>Venues</span><b>{d.venues.book} book · {d.venues.rfq} RFQ</b><small>Desk share of book depth {(d.bookShare * 100).toFixed(0)}%</small></div>
        <div className="card stat"><span>Quotes</span><b>{d.stats.quotes.toLocaleString("en-US")}</b><small>{(d.hitRatio * 100).toFixed(0)}% taken · {compactUsd(d.stats.rfqVolume)} filled by quote</small></div>
        <div className="card stat" style={{ gridColumn: "1 / -1" }}>
          <span>Curves</span>
          <b>{d.curves.toLocaleString("en-US")} markets</b>
          <small>
            {d.stats.repegs.toLocaleString("en-US")} re-pegs · {signedUsd(d.stats.repegPnl)} from re-pegs · the whole limit moves a player {+(d.config.curveMovePlayer * 100).toFixed(2)}% and a team {+(d.config.curveMoveTeam * 100).toFixed(2)}% · {d.config.repegOnModel ? "Follows the model value" : "Model following off"}
          </small>
        </div>
      </div>
      <div className="field">
        <span>Capital the desk quotes from</span>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <div className="input" style={{ width: 140 }}><input value={capital} onChange={(e) => setCapital(e.target.value.replace(/[^\d.]/g, ""))} placeholder="2000" aria-label="Desk capital" inputMode="decimal" /><span className="suffix">USD</span></div>
          <button className="btn" onClick={() => setCap(capital)} disabled={!(Number(capital) > 0)}>Set</button>
          <button className="btn btn-ghost" onClick={() => setCap(null)} disabled={d.config.capital === null}>Use all house equity</button>
        </div>
        <span className="dim" style={{ fontSize: 12 }}>One market holds at most {(d.config.marketShare * 100).toFixed(0)}% of the inventory limit. Players move to the book at {usd(d.config.promoteVolume, 0)} of real volume in 7 days from {d.config.promoteTraders} traders.</span>
      </div>
      <div className="field">
        <span>Move a market</span>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          <div className="input" style={{ flex: 1, minWidth: 120 }}><input value={pinSym} onChange={(e) => setPinSym(e.target.value.toUpperCase())} placeholder="MAHOMES" aria-label="Market symbol" /></div>
          <div className="seg" role="group" aria-label="Venue">
            {(["book", "rfq", "auto"] as const).map((v) => (
              <button key={v} type="button" aria-pressed={pinTo === v} onClick={() => setPinTo(v)}>{v === "book" ? "Book" : v === "rfq" ? "RFQ" : "Rule"}</button>
            ))}
          </div>
          <button className="btn" onClick={pin} disabled={!pinSym}>Apply</button>
        </div>
      </div>
      {d.positions.length > 0 && (
        <div className="card tbl-wrap">
          <table className="tbl tbl-tight">
            <thead><tr><th>Desk holds</th><th className="num">Notional</th><th className="num">Curve price</th></tr></thead>
            <tbody>
              {d.positions.map((p) => (
                <tr key={p.market}>
                  <td>
                    {p.market}
                    <small className="dim" style={{ display: "block", fontSize: 12 }}>{p.venue === "rfq" ? "RFQ" : "Book"}</small>
                  </td>
                  <td className={`num ${p.notional >= 0 ? "up" : "down"}`}>{usd(p.notional, 0)}</td>
                  <td className="num">
                    {price(p.curvePrice, 3)}
                    {p.peg > 0 ? (
                      <>
                        <small className="dim" style={{ display: "block", fontSize: 12 }}>peg {price(p.peg, 3)}</small>
                        <small className="dim" style={{ display: "block", fontSize: 12 }}>depth {compactCount.format(p.depth)}</small>
                      </>
                    ) : (
                      <small className="dim" style={{ display: "block", fontSize: 12 }}>no curve yet</small>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

export function AdminDrawer() {
  const [open, setOpen] = useAtom(adminOpenAtom);
  const [s, setS] = useState<AdminState | null>(null);
  const [user, setUser] = useState("");
  const [amount, setAmount] = useState("10000");
  const toast = useToast();

  const load = () => api<AdminState>("/api/admin/state").then(setS).catch((e) => toast({ title: "Admin console unavailable", body: (e as Error).message, tone: "down" }));
  useEffect(() => {
    if (open) load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("keydown", esc);
    return () => document.removeEventListener("keydown", esc);
  }, [open, setOpen]);
  if (!open) return null;

  const toggle = async (key: "mm" | "sim" | "registration", v: boolean) => {
    await api("/api/admin/toggle", { [key]: v }).catch((e) => toast({ title: "Couldn't change that setting", body: (e as Error).message, tone: "down" }));
    load();
  };
  const action = async (path: string, label: string) => {
    try {
      await api(path, {});
      toast({ title: label, tone: "up" });
      load();
    } catch (e) {
      toast({ title: `${label} failed`, body: (e as Error).message, tone: "down" });
    }
  };
  const deposit = async () => {
    try {
      await api("/api/admin/deposit", { username: user, amount });
      toast({ title: `Credited ${usd(amount)} to ${user}`, tone: "up" });
      load();
    } catch (e) {
      toast({ title: "Couldn't credit that account", body: (e as Error).message, tone: "down" });
    }
  };

  const Row = ({ label, k, help }: { label: string; k: "mm" | "sim" | "registration"; help: string }) => (
    <label style={{ display: "flex", gap: 12, alignItems: "flex-start", padding: "10px 0", borderBottom: "1px solid var(--border)" }}>
      <input type="checkbox" checked={!!s?.[k]} onChange={(e) => toggle(k, e.target.checked)} style={{ marginTop: 3 }} />
      <span>
        <b>{label}</b>
        <br />
        <span className="muted">{help}</span>
      </span>
    </label>
  );

  return (
    <>
      <div className="scrim" style={{ background: "rgba(4,7,10,.45)" }} onMouseDown={() => setOpen(false)} />
      <aside className="drawer" role="dialog" aria-modal="true" aria-label="Admin console">
        <div className="card-h">
          <h2>Admin console</h2>
          <button className="btn btn-ghost icon-btn" onClick={() => setOpen(false)} aria-label="Close admin console">
            <CloseIcon />
          </button>
        </div>
        <div className="card-b" style={{ overflowY: "auto", display: "flex", flexDirection: "column", gap: 16 }}>
          {s && (
            <div className="stats-row" style={{ gridTemplateColumns: "1fr 1fr" }}>
              <div className="card stat"><span>Insurance fund</span><b>{compactUsd(s.insurance)}</b></div>
              <div className="card stat"><span>House MM</span><b>{compactUsd(s.house)}</b></div>
              <div className="card stat"><span>Ledger total</span><b>{compactUsd(s.ledgerTotal)}</b><small>Deposits {compactUsd(s.totalDeposits)}</small></div>
              <div className="card stat"><span>Markets</span><b>{s.markets}</b></div>
              <div className="card stat" style={{ gridColumn: "1 / -1" }}><span>Waitlist</span><b>{s.waitlist ?? 0}</b><small>Emails left for an invitation, kept in data/waitlist.json</small></div>
            </div>
          )}
          <div>
            <Row label="The desk on the order books" k="mm" help="The house's ladder in every order-book market, sized from the desk's capital. RFQ markets are priced on request either way." />
            <Row label="Trader bot swarm" k="sim" help="120 trader bots, a sweep that trades every market about once a minute, 1,000 quoting bots ($100K each, their own logic) and 12 master desks that price from game performance." />
            <Row label="Open registration" k="registration" help="Lets anyone create an account with $100,000." />
          </div>
          <DeskAdmin />
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
            <button className="btn" onClick={() => action("/api/admin/force_funding", "Funding settled on every market")}>Settle funding now</button>
            <button className="btn" onClick={() => action("/api/admin/refresh", "Game data refresh queued")}>Refresh game data</button>
          </div>
          <div className="field">
            <span>Credit an account</span>
            <div style={{ display: "flex", gap: 8 }}>
              <div className="input" style={{ flex: 1 }}><input placeholder="username" value={user} onChange={(e) => setUser(e.target.value)} aria-label="Username to credit" /></div>
              <div className="input" style={{ width: 120 }}><input value={amount} onChange={(e) => setAmount(e.target.value)} aria-label="Amount" inputMode="decimal" /><span className="suffix">USD</span></div>
              <button className="btn" onClick={deposit} disabled={!user}>Credit</button>
            </div>
          </div>
          {s && (
            <div className="card">
              <table className="tbl">
                <thead><tr><th>Trader</th><th className="num">Equity</th><th className="num">Positions</th></tr></thead>
                <tbody>
                  {s.accounts.map((a) => (
                    <tr key={a.username}><td>{a.username}{a.isAdmin && <span className="dim"> · admin</span>}</td><td className="num">{usd(a.equity)}</td><td className="num">{a.positions}</td></tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      </aside>
    </>
  );
}
