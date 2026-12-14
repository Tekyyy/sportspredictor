import { useAtomValue, useSetAtom } from "jotai";
import { useCallback, useEffect, useRef, useState, type ReactElement } from "react";
import { AuthModal, Toasts } from "../components/chrome";
import { BrandMark } from "../components/common";
import { BoardIcon, GamesIcon, LeadersIcon, MoonIcon, PlayersIcon, PortfolioIcon, SunIcon, TeamsIcon, TradeIcon } from "../components/icons";
import { usd } from "../lib/format";
import { AdvancedStats } from "../trade/AdvancedStats";
import { authModalAtom, marketsAtom, meAtom, tokenAtom } from "../state/atoms";
import { useTheme } from "../state/live";
import { Dashboard } from "./Dashboard";
import { Franchises } from "./Franchises";
import { GamePage } from "./GamePage";
import { Games } from "./Games";
import { Leaders } from "./Leaders";
import { Players } from "./Players";
import { Portfolio } from "./Portfolio";
import { ProSwitch } from "./ProSwitch";
import { setHash } from "./mode";
import { LEAGUE_NAME, LEAGUE_SHORT, LEAGUES, parseSimpleHash, settleTradeIn, simpleHref, tradeHref, type League, type SimplePage, type SimpleRoute } from "./route";
import { TradePage } from "./TradePage";

const HOME: SimpleRoute = { page: "dashboard", arg: null, league: "pro" };

/** The simple view's current page, from the address (#/s/...). */
export function useSimpleRoute(): SimpleRoute {
  const [route, setRoute] = useState<SimpleRoute>(() => parseSimpleHash(location.hash) ?? HOME);
  useEffect(() => {
    const on = () => {
      const r = parseSimpleHash(location.hash);
      if (!r) return;
      setRoute((prev) => {
        if (prev.page === r.page && prev.arg === r.arg && prev.league === r.league) return prev;
        // a new page starts at the top; another market on the trade page too
        window.scrollTo({ top: 0 });
        return r;
      });
    };
    on();
    window.addEventListener("hashchange", on);
    return () => window.removeEventListener("hashchange", on);
  }, []);
  return route;
}

/** The same seven menus as Pro, in Pro's order. */
const NAV: { page: SimplePage; label: string; short: string; Icon: (p: { className?: string }) => ReactElement }[] = [
  { page: "dashboard", label: "Dashboard", short: "Board", Icon: BoardIcon },
  { page: "trade", label: "Trade", short: "Trade", Icon: TradeIcon },
  { page: "portfolio", label: "Portfolio", short: "Portfolio", Icon: PortfolioIcon },
  { page: "games", label: "Games", short: "Games", Icon: GamesIcon },
  { page: "players", label: "Players", short: "Players", Icon: PlayersIcon },
  { page: "franchises", label: "Franchises", short: "Teams", Icon: TeamsIcon },
  { page: "leaders", label: "Leaderboard", short: "Leaders", Icon: LeadersIcon },
];

/** The menus a league has: college has no franchise pages; in La Liga they are the clubs. */
const navFor = (league: League) =>
  NAV.filter((n) => !(league === "college" && n.page === "franchises")).map((n) => (league === "spain" && n.page === "franchises" ? { ...n, label: "Clubs", short: "Clubs" } : n));

/** The same page in another league (no market or game carried over). */
const pageIn = (page: SimplePage, league: League): SimplePage => (league === "college" && page === "franchises" ? "dashboard" : page);

function TopBar({ route, sideOpen, onOpenSide }: { route: SimpleRoute; sideOpen: boolean; onOpenSide: () => void }) {
  const me = useAtomValue(meAtom);
  const token = useAtomValue(tokenAtom);
  const setAuth = useSetAtom(authModalAtom);
  const [theme, setTheme] = useTheme();

  return (
    <header className="s-top">
      <div className="s-top__in">
        <a className="s-brand" href={simpleHref("dashboard")} aria-label="Franchise home">
          <BrandMark size={26} />
          <span>Franchise</span>
        </a>
        <button type="button" className="s-league-btn" aria-expanded={sideOpen} aria-controls="s-side" aria-label={`League: ${LEAGUE_NAME[route.league]}. Change league`} onClick={onOpenSide}>
          <span className="s-league-btn__full">{LEAGUE_NAME[route.league]}</span>
          <span className="s-league-btn__short">{LEAGUE_SHORT[route.league]}</span>
          <span aria-hidden="true">▾</span>
        </button>
        <nav className="s-nav" aria-label="Main">
          {navFor(route.league).map((n) => (
            <a key={n.page} href={simpleHref(n.page)} aria-current={route.page === n.page ? "page" : undefined}>
              <span className="s-nav__full">{n.label}</span>
              <span className="s-nav__short">{n.short}</span>
            </a>
          ))}
        </nav>
        <div className="s-top__right">
          <ProSwitch />
          <button
            type="button"
            className="s-icon-btn"
            onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
            aria-label={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
            title={theme === "dark" ? "Light theme" : "Dark theme"}
          >
            {theme === "dark" ? <SunIcon /> : <MoonIcon />}
          </button>
          {token && me ? (
            <a className="s-balance" href={simpleHref("portfolio")} title="Your portfolio">
              <small>Balance</small>
              <b>{usd(me.equity)}</b>
            </a>
          ) : (
            <button type="button" className="s-btn s-btn--primary s-btn--sm" onClick={() => setAuth("waitlist")}>
              Join the waitlist
            </button>
          )}
        </div>
      </div>
    </header>
  );
}

function TabBar({ route }: { route: SimpleRoute }) {
  const nav = navFor(route.league);
  return (
    <nav className="s-tabs" aria-label="Main" style={{ gridTemplateColumns: `repeat(${nav.length}, minmax(0, 1fr))` }}>
      {nav.map((n) => (
        <a key={n.page} href={simpleHref(n.page)} aria-current={route.page === n.page ? "page" : undefined}>
          <n.Icon className="icon s-tabs__icon" />
          <span>{n.short}</span>
        </a>
      ))}
    </nav>
  );
}

/** The league list down the left: the logo, then Pro football and College football (names only).
 *  Fixed beside the page on desktops, narrow on small laptops, and a slide-out drawer on phones. */
function SideBar({ route, open, onClose }: { route: SimpleRoute; open: boolean; onClose: () => void }) {
  const first = useRef<HTMLAnchorElement>(null);
  useEffect(() => {
    if (!open) return;
    const opener = document.activeElement as HTMLElement | null;
    first.current?.focus();
    const esc = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    document.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("keydown", esc);
      opener?.focus?.();
    };
  }, [open, onClose]);
  return (
    <>
      <aside className={`s-side${open ? " is-open" : ""}`} id="s-side" aria-label="Leagues">
        <a className="s-brand s-side__brand" href={simpleHref("dashboard")} aria-label="Franchise home" onClick={onClose}>
          <BrandMark size={26} />
          <span>Franchise</span>
        </a>
        <nav className="s-side__list" aria-label="League">
          {LEAGUES.map((l, i) => (
            <a
              key={l}
              ref={i === 0 ? first : undefined}
              href={simpleHref(pageIn(route.page, l), null, undefined, l)}
              aria-current={route.league === l ? "true" : undefined}
              title={LEAGUE_NAME[l]}
              onClick={onClose}
            >
              <span className="s-side__full">{LEAGUE_NAME[l]}</span>
              <span className="s-side__short">{LEAGUE_SHORT[l]}</span>
            </a>
          ))}
        </nav>
      </aside>
      {open && <div className="s-side__scrim" onClick={onClose} aria-hidden="true" />}
    </>
  );
}

/** The trade page. Without a market in the address it picks one once (your biggest holding,
 *  else the Chiefs) and writes it there, so the page never drifts and the Pro switch keeps it. */
function TradeRoute({ arg, league }: { arg: string | null; league: League }) {
  const token = useAtomValue(tokenAtom);
  const me = useAtomValue(meAtom);
  const markets = useAtomValue(marketsAtom);
  const target = arg ? null : settleTradeIn(league, Boolean(token), me ? me.positions : null, markets);
  useEffect(() => {
    if (target) setHash(target);
  }, [target]);
  // a market shown under the other league's address (an old link) moves to its own league
  const own = arg ? markets.find((m) => m.symbol === arg)?.league ?? (markets.length ? "pro" : null) : null;
  useEffect(() => {
    if (arg && own && own !== league) setHash(tradeHref(arg, own));
  }, [arg, own, league]);
  if (!arg) {
    return (
      <div className="s-page" aria-busy="true">
        <span className="s-skel" style={{ width: 260, height: 48 }} />
        <span className="s-skel" style={{ height: 320, marginTop: 24 }} />
      </div>
    );
  }
  return <TradePage symbol={arg} />;
}

export function SimpleApp() {
  const route = useSimpleRoute();
  const [sideOpen, setSideOpen] = useState(false);
  const closeSide = useCallback(() => setSideOpen(false), []);
  return (
    <div className="simple">
      <a className="s-skip" href="#s-main" onClick={(e) => { e.preventDefault(); document.getElementById("s-main")?.focus(); }}>
        Skip to content
      </a>
      <SideBar route={route} open={sideOpen} onClose={closeSide} />
      <TopBar route={route} sideOpen={sideOpen} onOpenSide={() => setSideOpen(true)} />
      <main className="s-main" id="s-main" tabIndex={-1}>
        {route.page === "dashboard" && <Dashboard />}
        {route.page === "trade" && <TradeRoute arg={route.arg} league={route.league} />}
        {route.page === "portfolio" && <Portfolio />}
        {route.page === "games" && (route.arg ? <GamePage key={route.league + route.arg} id={route.arg} /> : <Games key={route.league} />)}
        {route.page === "players" && <Players key={route.league} />}
        {route.page === "franchises" && <Franchises />}
        {route.page === "leaders" && <Leaders />}
      </main>
      <TabBar route={route} />
      <AuthModal />
      <AdvancedStats />
      <Toasts />
    </div>
  );
}
