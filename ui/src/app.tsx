import { useAtomValue, useSetAtom, useStore } from "jotai";
import { useEffect } from "react";
import { AdminDrawer, AuthModal, Toasts, LeagueRail, TopBar } from "./components/chrome";
import { Dashboard } from "./pages/Dashboard";
import { GamePage } from "./pages/GamePage";
import { GamesPage } from "./pages/Games";
import { PortfolioPage } from "./pages/Portfolio";
import { FranchisesPage, LeadersPage, PlayersPage } from "./pages/Screeners";
import { TradePage } from "./pages/Trade";
import { AdvancedStats } from "./trade/AdvancedStats";
import { authModalAtom, modeAtom, tokenAtom } from "./state/atoms";
import { useHashRoute, useLeagueData, useLeagueSync, useLiveData, useTheme } from "./state/live";
import { setHash } from "./simple/mode";
import { hashForMode } from "./simple/route";
import { SimpleApp } from "./simple/SimpleApp";

// Old links to /app/#/join open the waitlist; /app/#/signin (no longer linked while
// accounts are by invitation) still opens sign-in. Either shows over the
// home page, or just the home page when signed in.
function useAuthLinks() {
  const setAuth = useSetAtom(authModalAtom);
  const token = useAtomValue(tokenAtom);
  const store = useStore();
  useEffect(() => {
    const check = () => {
      const page = location.hash.replace(/^#\/?/, "").split("/")[0];
      if (page !== "join" && page !== "signin") return;
      setHash(store.get(modeAtom) === "simple" ? "#/s/home" : "#/dashboard");
      if (!token) setAuth(page === "join" ? "waitlist" : "login");
    };
    check();
    window.addEventListener("hashchange", check);
    return () => window.removeEventListener("hashchange", check);
  }, [setAuth, token, store]);
}

// A link from the other mode (a Pro link opened in simple mode, or the reverse)
// moves to the matching page of this mode. The mode is read when the link
// fires, not when the listener was made: the Pro switch changes the mode and
// the address in one click, before this component renders again.
function useModeLinks() {
  const store = useStore();
  useEffect(() => {
    const fix = () => {
      const next = hashForMode(store.get(modeAtom), location.hash);
      if (next) setHash(next);
    };
    window.addEventListener("hashchange", fix);
    return () => window.removeEventListener("hashchange", fix);
  }, [store]);
}

export function App() {
  useTheme();
  useLiveData();
  useLeagueData();
  useLeagueSync();
  const mode = useAtomValue(modeAtom);
  useAuthLinks();
  useModeLinks();
  const route = useHashRoute();

  if (mode === "simple") return <SimpleApp />;

  return (
    <div className="app">
      <TopBar />
      <LeagueRail />
      <main style={{ flex: 1, minHeight: 0 }}>
        {route.page === "dashboard" && <Dashboard key={route.league} />}
        {route.page === "trade" && <TradePage symbol={route.arg} />}
        {route.page === "portfolio" && <PortfolioPage />}
        {route.page === "games" && (route.arg ? <GamePage key={route.league + route.arg} id={route.arg} /> : <GamesPage key={route.league} />)}
        {route.page === "players" && <PlayersPage key={route.league} />}
        {route.page === "franchises" && <FranchisesPage />}
        {route.page === "leaders" && <LeadersPage />}
      </main>
      <AuthModal />
      <AdvancedStats />
      <AdminDrawer />
      <Toasts />
    </div>
  );
}
