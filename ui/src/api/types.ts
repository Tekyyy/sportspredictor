export type Kind = "team" | "player";
export type Pos = "QB" | "RB" | "WR" | "TE" | "EDGE" | "DL" | "LB" | "CB" | "S" | "GK" | "DEF" | "MID" | "FWD";
export type Side = "buy" | "sell";

export interface FundingSummary {
  predicted: number;
  intervalSecs: number;
  nextTs: number;
  last: number | null;
  skew: number;
  cap: number;
  /** the oracle P = w_I·I + (1 − w_I)·E, and w_I */
  oracle: number;
  wInternal: number;
}

export interface MarketSummary {
  symbol: string;
  kind: Kind;
  name: string;
  team: string;
  pos: Pos | null;
  slot: string;
  espnId: string;
  image: string;
  mark: number;
  index: number;
  anchor: number;
  last: string | null;
  bid: string | null;
  ask: string | null;
  open24h: number;
  high24h: number;
  low24h: number;
  change24h: number;
  volume24h: number;
  openInterest: string;
  openInterestUsd: number;
  funding: FundingSummary;
  maxLeverage: number;
  maintRate: number;
  mult: string;
  tick: string;
  priceDp: number;
  status: string;
  gameWindow: boolean;
  delisted: boolean;
  /** when a closed (settled) market closed, unix seconds */
  delistedTs?: number | null;
  /** pro, college (players only) or spain (clubs and players); markets from before leagues are pro */
  league?: "pro" | "college" | "spain";
  /** how it trades: on the order book, or by quote from the desk (RFQ); bid and ask are then the desk's */
  venue?: "book" | "rfq";
}

/** A firm two-way price from the desk for `qty` contracts (RFQ markets). */
export interface Quote {
  id: number;
  market: string;
  qty: string;
  /** what you get selling; null when the desk has no room on that side for this size */
  bid: string | null;
  /** what you pay buying */
  ask: string | null;
  maxBuyQty: string;
  maxSellQty: string;
  mark: number;
  createdMs: number;
  expiresMs: number;
}

export interface LiqEvent {
  ts: number;
  market: string;
  side: "long" | "short";
  qty: string;
  price: string;
  notional: string;
  badDebt: string;
}

export interface FeedMeta {
  source: string;
  fetchedTs: number;
  scoresTs: number;
  season: number;
  seasonType: number;
  week: number;
}

export interface MarketsSnapshot {
  ts: number;
  markets: MarketSummary[];
  insurance: string;
  feed: FeedMeta | null;
  liquidations: LiqEvent[];
}

/** One funding computation (Entropy-style): the oracle P = w_I·I + (1 − w_I)·E, then
 *  F = scale × [P̄ + clamp(r − P̄, ±0.05%)] per 8h, cut to the interval and capped. */
export interface FundingLegs {
  /** I: 5-minute EMA of the book mid */
  internal: number;
  /** E: the model's fair value */
  external: number;
  /** w_I, from 0.05 to 0.95 with depth */
  wInternal: number;
  /** two-sided depth within 200 bps that earned it (USD) */
  depthUsd: number;
  oracle: number;
  /** P̄: time-weighted impact premium over the oracle this interval */
  premiumAvg: number;
  /** r, per 8h */
  interest: number;
  clampTerm: number;
  funding8h: number;
  scale: number;
  skew: number;
  cap: number;
  raw: number;
  rate: number;
  intervalSecs: number;
}

export interface PublicTrade {
  tsMs: number;
  price: string;
  qty: string;
  side: Side;
}

/** A career table for one category (passing, rushing…): a row per season, and totals. */
export interface CareerTable {
  name: string;
  title: string;
  labels: string[];
  descriptions: string[];
  rows: { season: string; team: string; stats: string[] }[];
  totals: string[];
}

export interface GameLogGame {
  id: string;
  week: number | null;
  date: string;
  atVs: string;
  opp: string;
  result: string;
  score: string;
  stats: string[];
}

/** Advanced stats for one player (ESPN, cached 10 minutes), with the model's inputs. */
export interface PlayerStats {
  symbol: string;
  name: string;
  pos: string | null;
  team: string;
  espnId: string;
  model: Record<string, unknown> | null;
  career: CareerTable[] | null;
  gameLog: { season: string; groups: { title: string; span: number }[]; labels: string[]; descriptions: string[]; games: GameLogGame[]; totals: string[] } | null;
  splits: { season: string; labels: string[]; descriptions: string[]; groups: { name: string; title: string; rows: { name: string; stats: string[] }[] }[] } | null;
  /** the model's value for each career season (oldest first), $M */
  history: SeasonValue[] | null;
  /** the market as traded here: [unix seconds, price] */
  traded: { mark: [number, number][]; fair: [number, number][]; now: number } | null;
}

export interface SeasonValue {
  season: string;
  team: string;
  gp: number;
  ppg: number;
  z: number;
  age: number;
  value: number;
}

/** One playoff game, from the franchise's side. */
export interface PlayoffGame {
  round: string;
  title: string;
  opp: string;
  atVs: string;
  result: "W" | "L";
  score: string;
}

/** One season of a franchise (ESPN), with the form model's value on today's base, $B. */
export interface TeamSeason {
  season: number;
  record: string;
  wins: number;
  losses: number;
  ties: number;
  pct: number;
  pf: number;
  pa: number;
  diff: number;
  /** how the regular season finished, read from the playoff games */
  finish: "division" | "wildcard" | null;
  bye: boolean;
  home: string;
  road: string;
  div: string;
  conf: string;
  division: boolean;
  playoffs: PlayoffGame[];
  run: string;
  form: number;
  value: number;
}

export interface TeamAchievements {
  since: number | null;
  seasons: number;
  record: string;
  pct: number;
  playoffRecord: string;
  superBowls: { season: number; title: string }[];
  conference: number[];
  divisions: number[];
  playoffs: number[];
  best: { season: number; record: string; pct: number } | null;
}

/** A player listed on Franchise for this team: today's value, career peak and awards. */
export interface TeamRosterPlayer {
  symbol: string;
  name: string;
  pos: string | null;
  slot: string;
  image: string;
  value: number;
  mark: number;
  age: number;
  status: string;
  firstSeason: string | null;
  seasons: number;
  peak: { season: string; value: number; team: string } | null;
  /** [season, model value $M], oldest first */
  values: [string, number][];
  awards: { season: string; name: string }[];
}

export interface TeamGame {
  ts: number;
  value: number;
  week?: number;
  result?: "W" | "L" | "T";
  atVs?: string;
  opp?: string;
  score?: string;
  record?: string;
  label: string;
}

/** Advanced stats for one franchise (ESPN history since 2002, cached), with the live model. */
export interface TeamStats {
  symbol: string;
  name: string;
  espnId: string;
  base: number;
  season: number;
  model: Record<string, unknown> | null;
  seasons: TeamSeason[];
  achievements: TeamAchievements;
  roster: TeamRosterPlayer[];
  thisSeason: TeamGame[];
  traded: { mark: [number, number][]; fair: [number, number][]; now: number } | null;
}

/** One event of the live order flow: an order resting, leaving the book, or a fill. */
export interface FlowEvent {
  seq: number;
  tsMs: number;
  kind: "add" | "cancel" | "fill";
  side: Side;
  price: string;
  qty: string;
  /** who placed it: the house, a bot, a master desk or a trader */
  src: "house" | "bot" | "master" | "trader";
}

/** The flow since the last frame, with the current depth (every 100ms). */
export interface FlowFrame {
  market: string;
  seq: number;
  mark: number;
  bids: [string, string][];
  asks: [string, string][];
  events: FlowEvent[];
}

export interface BookView {
  market: string;
  venue?: "book" | "rfq";
  /** RFQ markets: the desk's standing price for an impact-sized trade (the levels are empty) */
  deskQuote?: { bid: number; ask: number; depthUsd: number } | null;
  mark: number;
  index: number;
  anchor: number;
  bids: [string, string][];
  asks: [string, string][];
  trades: PublicTrade[];
  fundingLegs: FundingLegs;
}

export interface GameSide {
  abbr: string;
  score: number | null;
  record: string | null;
}

export interface Game {
  id: string;
  ts: number;
  week: number;
  state: "pre" | "in" | "post";
  detail: string;
  shortDetail: string;
  home: GameSide;
  away: GameSide;
  spreadText: string | null;
  spreadHome: number | null;
  overUnder: number | null;
  tv: string | null;
  venue: string | null;
  city: string | null;
  homeWinProb: number | null;
  situation: string | null;
  polymarket: PolyOdds | null;
  kalshi: KalshiOdds | null;
}

export interface KalshiOdds {
  eventTicker: string;
  homeProb: number;
  awayProb: number;
  /** soccer: the draw */
  drawProb?: number | null;
  homeBid: number | null;
  homeAsk: number | null;
  volume: number;
  openInterest: number;
  updatedTs: number;
}

export type Venue = "polymarket" | "kalshi";

export interface VenueSide {
  abbr: string;
  prob: number | null;
  bid: number | null;
  ask: number | null;
}

/** One game's market on Polymarket or Kalshi, normalised by the server. */
export interface VenueMarket {
  source: Venue;
  url: string;
  title: string;
  updatedTs: number;
  home: VenueSide;
  away: VenueSide;
  /** soccer: the draw's market */
  draw?: VenueSide | null;
  volume: number;
  volume24h: number | null;
  liquidity: number | null;
  openInterest: number | null;
  history: [number, number][];
  spreads: { team: string; line: number; prob: number }[];
  totals: { line: number; over: number }[];
}

export interface GameDetail {
  game: Game;
  homeImpliedWinProb: number | null;
  home: { team: TeamInfo | null; standing: Standing | null; record: string | null };
  away: { team: TeamInfo | null; standing: Standing | null; record: string | null };
}

export interface PolyOdds {
  slug: string;
  homeProb: number;
  awayProb: number;
  /** soccer: the draw */
  drawProb?: number | null;
  homeBid: number | null;
  homeAsk: number | null;
  volume: number;
  moneylineVolume: number;
  liquidity: number;
  updatedTs: number;
}

export interface TeamInfo {
  abbr: string;
  espnId: string;
  name: string;
  short: string;
  location: string;
  color: string;
  altColor: string;
  logo: string;
  base: number;
}

export interface Standing {
  conference: string;
  wins: number;
  losses: number;
  ties: number;
  pointsFor: number;
  pointsAgainst: number;
  pointDiff: number;
  streak: number;
  seed: number | null;
}

export interface TeamValuation {
  base: number;
  winPct: number;
  recordAdj: number;
  pointDiffAdj: number;
  streakAdj: number;
  playoffAdj: number;
  liveAdj: number;
  form: number;
  value: number;
}

export interface PlayerValuation {
  ppgSeason: number;
  ppgLast5: number;
  ppgBlend: number;
  replacement: number;
  elite: number;
  z: number;
  apy: number;
  age: number;
  effYears: number;
  availability: number;
  status: string;
  value: number;
}

/** A Spanish player's transfer value: output × club size × role × age × availability. */
export interface SoccerValuation {
  /** goals + assists a game (forwards, midfielders), or the club's goals let in a game (defenders, keepers) */
  perGame: number;
  replacement: number;
  elite: number;
  z: number;
  /** $M for a regular starter at a $1B club */
  base: number;
  clubScale: number;
  startsShare: number;
  role: number;
  age: number;
  ageFactor: number;
  availability: number;
  status: string;
  value: number;
}

export interface GameLogEntry {
  eventId: string;
  ts: number;
  opp: string;
  atVs: string;
  result: string;
  score: string;
  fpts: number;
}

export interface PlayerInfo {
  espnId: string;
  name: string;
  team: string;
  pos: Pos;
  slot: string;
  age: number;
  jersey: string;
  headshot: string;
  status: string;
  injuryNote: string | null;
  gameLog: GameLogEntry[];
  statLabels: string[];
  statValues: string[];
  news: string | null;
  /** this season's counting stats (soccer: gp = appearances, starts, goals, assists…) */
  season?: Record<string, number>;
}

export interface FundingEvent {
  ts: number;
  market: string;
  mark: number;
  index: number;
  legs: FundingLegs;
}

export interface MarketDetail {
  summary: MarketSummary;
  book: { bids: [string, string][]; asks: [string, string][] };
  trades: PublicTrade[];
  valuation: TeamValuation | PlayerValuation | SoccerValuation | null;
  fundingLegs: FundingLegs;
  fundingHistory: FundingEvent[];
  anchorHistory: [number, number][];
  premiumAvg: number;
  team: TeamInfo | null;
  standing: { record: string; conference: string; pointDiff: number; streak: number; seed: number | null; pointsFor: number; pointsAgainst: number } | null;
  nextGame: Game | null;
  lastGame: Game | null;
  roster: { symbol: string; name: string; pos: Pos; mark: number; image: string; status: string }[];
  player: PlayerInfo | null;
  valuePath: { ts: number; value: number; label: string; week?: number }[] | null;
}

export interface Position {
  market: string;
  kind: Kind;
  name: string;
  team: string;
  image: string;
  size: string;
  entry: string;
  mark: number;
  notional: string;
  margin: string;
  leverage: number;
  upnl: string;
  upnlPct: number;
  realized: string;
  funding: string;
  liqPrice: string | null;
  openedTs: number;
  nextFundingTs: number;
  predictedFunding: number;
  priceDp: number;
}

export interface OpenOrder {
  id: number;
  market: string;
  side: Side;
  price: string;
  qty: string;
  remaining: string;
  ts: number;
}

export interface Fill {
  ts: number;
  market: string;
  side: Side;
  price: string;
  qty: string;
  fee: string;
  realized: string;
  role: string;
}

export interface FundingPayment {
  ts: number;
  market: string;
  rate: number;
  size: string;
  amount: string;
}

export interface Me {
  account: { id: number; username: string; balance: string; isAdmin: boolean; kind: string; createdTs: number };
  equity: string;
  upnl: string;
  marginUsed: string;
  freeCollateral: string;
  maintenance: string;
  grossNotional: string;
  accountLeverage: number;
  deposits: string;
  pnl: string;
  defaultLeverage: number;
  leverage: Record<string, number>;
  positions: Position[];
  orders: OpenOrder[];
  fills: Fill[];
  fundingPayments: FundingPayment[];
}

export interface OrderAck {
  orderId: number;
  status: "filled" | "partial" | "resting" | "cancelled";
  filled: string;
  avgPrice: string | null;
  remaining: string;
}

export interface LeaderRow {
  username: string;
  kind: string;
  style: string | null;
  equity: string;
  pnl: string;
  pnlPct: number;
  positions: number;
  top: { market: string; size: string } | null;
}
