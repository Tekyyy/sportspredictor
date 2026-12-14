import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { useCallback, useEffect, useRef } from "react";
import { api, saveToken, sessionGone, setClientToken } from "../api/client";
import type { BookView, FlowFrame, MarketsSnapshot, Me } from "../api/types";
import { saveLeague } from "../simple/mode";
import { leagueFromHash, setCurrentLeague } from "../simple/route";
import {
  bookAtom,
  collegeTeamsAtom,
  spainTeamsAtom,
  connectionAtom,
  flowAtom,
  flowRateAtom,
  leagueAtom,
  marketsAtom,
  marketsMetaAtom,
  meAtom,
  parseHash,
  routeAtom,
  sparklinesAtom,
  subscriptionAtom,
  teamsAtom,
  themeAtom,
  toastsAtom,
  tokenAtom,
  type TeamRow,
  type Toast,
} from "./atoms";

/** One websocket for the whole app: markets + your account every second,
 *  the subscribed market's book every half second. Reconnects with backoff. */
export function useLiveData() {
  const [token, setToken] = useAtom(tokenAtom);
  const sub = useAtomValue(subscriptionAtom);
  const setMarkets = useSetAtom(marketsAtom);
  const setMeta = useSetAtom(marketsMetaAtom);
  const setMe = useSetAtom(meAtom);
  const setBook = useSetAtom(bookAtom);
  const setFlow = useSetAtom(flowAtom);
  const setFlowRate = useSetAtom(flowRateAtom);
  const rateRef = useRef<{ t: number; n: number }[]>([]);
  const setConn = useSetAtom(connectionAtom);
  const wsRef = useRef<WebSocket | null>(null);
  const subRef = useRef(sub);
  const tokenRef = useRef(token);
  subRef.current = sub;
  tokenRef.current = token;

  const applySnapshot = useCallback(
    (s: MarketsSnapshot) => {
      setMarkets(s.markets);
      setMeta({ ts: s.ts, insurance: s.insurance, feed: s.feed, liquidations: s.liquidations });
    },
    [setMarkets, setMeta],
  );

  useEffect(() => {
    api<MarketsSnapshot>("/api/markets").then(applySnapshot).catch(() => undefined);
    let closed = false;
    let retry = 0;
    let timer: number | undefined;
    const connect = () => {
      const proto = location.protocol === "https:" ? "wss" : "ws";
      const t = tokenRef.current;
      const ws = new WebSocket(`${proto}://${location.host}/ws${t ? `?token=${encodeURIComponent(t)}` : ""}`);
      wsRef.current = ws;
      setConn("connecting");
      ws.onopen = () => {
        retry = 0;
        setConn("live");
        if (subRef.current) ws.send(JSON.stringify({ sub: subRef.current }));
      };
      ws.onmessage = (ev) => {
        try {
          const msg = JSON.parse(ev.data as string) as { t: string; d: unknown };
          if (msg.t === "markets") applySnapshot(msg.d as MarketsSnapshot);
          else if (msg.t === "me") setMe(msg.d as Me);
          else if (msg.t === "book") {
            const b = msg.d as BookView;
            if (b.market === subRef.current) setBook(b);
          } else if (msg.t === "flow") {
            const f = msg.d as FlowFrame;
            if (f.market !== subRef.current) return;
            // the depth moves at 10 frames a second; trades and stats keep the 500ms book
            setBook((b) => (b && b.market === f.market ? { ...b, bids: f.bids, asks: f.asks, mark: f.mark } : b));
            if (f.events.length) {
              const fresh = [...f.events].reverse();
              setFlow((prev) => {
                const top = prev[0]?.seq ?? 0;
                return [...fresh.filter((e) => e.seq > top), ...prev].slice(0, 120);
              });
              const now = performance.now();
              const win = rateRef.current.filter((r) => now - r.t < 3000);
              win.push({ t: now, n: f.events.length });
              rateRef.current = win;
              setFlowRate(win.reduce((s, r) => s + r.n, 0) / 3);
            }
          }
        } catch {
          /* ignore malformed frames */
        }
      };
      ws.onclose = () => {
        if (closed) return;
        setConn("offline");
        retry = Math.min(retry + 1, 6);
        timer = window.setTimeout(connect, 500 * 2 ** retry);
      };
    };
    connect();
    return () => {
      closed = true;
      window.clearTimeout(timer);
      wsRef.current?.close();
    };
  }, [applySnapshot, setConn, setMe, setBook]);

  // keep the socket's subscription + auth in sync without reconnecting
  useEffect(() => {
    const ws = wsRef.current;
    if (sub) {
      setBook(null);
      setFlow([]);
      setFlowRate(0);
      rateRef.current = [];
    }
    if (ws && ws.readyState === WebSocket.OPEN && sub) ws.send(JSON.stringify({ sub }));
  }, [sub, setBook, setFlow, setFlowRate]);

  useEffect(() => {
    setClientToken(token);
    saveToken(token);
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(token ? { auth: token } : { logout: true }));
    }
    if (!token) {
      setMe(null);
      return;
    }
    let current = true;
    let retry = 0;
    const load = () =>
      api<Me>("/api/me")
        .then((m) => current && setMe(m))
        .catch((e) => {
          if (!current) return;
          if (sessionGone(e)) {
            // the server no longer knows this session (a stale token from a previous
            // run): signed out everywhere, so nothing waits on an account that never loads
            setClientToken(null);
            saveToken(null);
            setMe(null);
            setToken(null);
            return;
          }
          // the server is down or restarting: keep the session and try again
          retry = window.setTimeout(load, 5_000);
        });
    load();
    return () => {
      current = false;
      window.clearTimeout(retry);
    };
  }, [token, setMe, setToken]);
}

/** League reference data that changes slowly. */
export function useLeagueData() {
  const setTeams = useSetAtom(teamsAtom);
  const setCollegeTeams = useSetAtom(collegeTeamsAtom);
  const setSpainTeams = useSetAtom(spainTeamsAtom);
  const setSparks = useSetAtom(sparklinesAtom);
  useEffect(() => {
    const loadTeams = () => {
      api<{ teams: TeamRow[] }>("/api/teams")
        .then((r) => setTeams(Object.fromEntries(r.teams.map((t) => [t.team.abbr, t]))))
        .catch(() => undefined);
      api<{ teams: TeamRow[] }>("/api/teams?league=college")
        .then((r) => setCollegeTeams(Object.fromEntries(r.teams.map((t) => [t.team.abbr, t]))))
        .catch(() => undefined);
      api<{ teams: TeamRow[] }>("/api/teams?league=spain")
        .then((r) => setSpainTeams(Object.fromEntries(r.teams.map((t) => [t.team.abbr, t]))))
        .catch(() => undefined);
    };
    const loadSparks = () => api<Record<string, number[]>>("/api/sparklines").then(setSparks).catch(() => undefined);
    loadTeams();
    loadSparks();
    const a = window.setInterval(loadTeams, 120_000);
    const b = window.setInterval(loadSparks, 60_000);
    return () => {
      window.clearInterval(a);
      window.clearInterval(b);
    };
  }, [setTeams, setCollegeTeams, setSpainTeams, setSparks]);
}

/** The league follows the address: links built without one stay in it, and it's remembered. */
export function useLeagueSync() {
  const setLeague = useSetAtom(leagueAtom);
  useEffect(() => {
    const on = () => {
      const league = leagueFromHash(location.hash);
      if (!league) return;
      setCurrentLeague(league);
      saveLeague(league);
      setLeague(league);
    };
    on();
    window.addEventListener("hashchange", on);
    return () => window.removeEventListener("hashchange", on);
  }, [setLeague]);
}

export function useHashRoute() {
  const [route, setRoute] = useAtom(routeAtom);
  useEffect(() => {
    const on = () => {
      setRoute(parseHash(location.hash));
      window.scrollTo({ top: 0 });
    };
    window.addEventListener("hashchange", on);
    return () => window.removeEventListener("hashchange", on);
  }, [setRoute]);
  return route;
}

export function useTheme() {
  const [theme, setTheme] = useAtom(themeAtom);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem("gridiron.theme", theme);
    } catch {
      /* ignore */
    }
  }, [theme]);
  return [theme, setTheme] as const;
}

let toastId = 0;
export function useToast() {
  const set = useSetAtom(toastsAtom);
  return useCallback(
    (t: Omit<Toast, "id">) => {
      const id = ++toastId;
      set((ts) => [...ts.slice(-3), { ...t, id }]);
      window.setTimeout(() => set((ts) => ts.filter((x) => x.id !== id)), 4200);
    },
    [set],
  );
}
