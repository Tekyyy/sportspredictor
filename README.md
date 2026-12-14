# Franchise

**A self-hosted perpetual futures exchange for pro football.** Go long or short on what
all 32 franchises are worth, or on the market value of every starter with box-score
stats (544 players, offense and defense), priced by an oracle that follows the live
2026 season. Every game opens a read-only window onto its Polymarket and Kalshi markets.

Built on the architecture of [private-perps](https://github.com/Tekyyy/private-perps):
a Rust price-time-priority matching engine, an in-memory authoritative exchange
with cross margin, liquidations, an insurance fund and funding, an oracle-anchored
index, and a React terminal. Play money only.

---

## Run it

You need **Node 20+** on Windows and **Rust inside WSL** (the same split
private-perps uses: Windows has no MSVC linker here).

```powershell
.\run.ps1
```

Open **http://127.0.0.1:7878/app/**. Visitors join the waitlist from the app's top bar;
their emails are saved to `data/waitlist.json` and counted in the admin console. Existing accounts sign in at `/app/#/signin`, which nothing links to.
New accounts are made through `POST /api/register` while registration is switched on,
and every account starts with $100,000.

On Linux, macOS or inside WSL: `./run.sh`.

The first boot creates an `admin` account and prints its password once. Set
`GRIDIRON_ADMIN_PASSWORD` before that first boot to choose it. The admin console
is under your username in the top right. It has switches for the market maker,
the bot swarm and registration, plus "settle funding now", "refresh game data"
and account credits.

Everything persists in `data/state.json` (every 15 seconds and on Ctrl-C) and
`data/candles.json` (chart history, every 3 minutes). Delete both for a factory reset.

### Development

```powershell
cd ui; npm run dev          # Vite on :5173, proxies /api and /ws to :7878
```

```bash
cargo test --workspace      # in WSL — 34 tests: matching, margin, liquidation,
                            # funding zero-sum, persistence, bot-swarm conservation,
                            # Polymarket matching, and the risk-review regressions
```

---

## What you can trade

| | Franchises | Players |
|---|---|---|
| Markets | All 32 franchises | Every starter with box-score stats: QB, RB, WR1–3, TE, both edge rushers, interior DL, LBs, both CBs, both safeties (≈17 a team, 544 total) |
| Price | Franchise value in **$B** | Player market value in **$M** |
| Contract | $100 × price | $1 × price |
| Tick | 0.001 ($1M) | 0.01 ($10K) |
| Max leverage | 10× | QB/WR/TE 5×, RB and defense 4×; **new leverage capped at 2× while Out / IR / suspended** |
| Maintenance | 1 / (2 × max leverage) | 1 / (2 × the position's base max leverage) — an injury designation doesn't move it |
| Funding | every hour, on the hour (UTC) | every hour, on the hour (UTC) |

Fees: 5 bps taker, 1 bp maker, 50 bps on liquidation, all paid into the insurance fund.
Orders: market, limit (GTC / IOC / FOK), post-only, reduce-only. Limit prices must be
within 25% of mark, and market orders sweep at most 10% away. The margin check
charges the immediate loss of any fill worse than mark, so two accounts can't
trade far from mark and leave the hole to the insurance fund. Self-trade prevention
cancels your own resting orders that an incoming order would cross. Accounts that
fall below initial margin have their resting orders cancelled.

---

## How prices are anchored

```
Oracle P = w · I + (1 − w) · E                      clamped to E ± 35%
  I = EMA₅ₘ(book mid)                               the internal price
  E = FairValue                                     the external reference
  w = 0.05 + 0.90 · D / (D + D½)                    0.05 … 0.95
  D = two-sided depth within 2% of the mid, each level discounted linearly by its
      distance; the smaller side counts. Rises with a 60s time constant, falls at once.
  D½ = $1M for franchises, $100K for players (the depth at which the book gets half its weight)
Mark  = EMA of the impact price, λ rising with |impact − mark|, step capped at 2%/s
```

The oracle is the blended formula Entropy uses for its pre-IPO perps: a thin book barely moves it and a deep one carries it, and since
depth is credited slowly and withdrawn instantly, a wall that is flashed and pulled
buys no weight. Entropy's external leg is aggregated private-market data; ours is
**FairValue**, and the difference is where it comes from: our own valuation models, fed by ESPN's public
football endpoints (standings, schedule and odds, depth charts, injuries, per-player
season and last-five-game stats). The feed reads the scoreboard every 20s while a
game is live, every minute from half an hour before a kickoff, and every 5 minutes
otherwise. Standings, rosters and depth charts (injuries) refresh every 2 hours;
players' stat lines refresh 15 minutes after any game goes final and every 6 hours
for the news; weeks whose games are all final are never read again. The last good
pull is cached in `data/feed_cache.json`, so the venue boots offline.

### Caching — nothing waits on ESPN

- **Pictures.** Team logos and headshots are served from `/img/…`, never from ESPN's
  image servers. Each is fetched once as a thumbnail (~20–30 KB instead of ESPN's
  ~230 KB headshot), kept in `data/img/` and in memory, and sent with a week-long
  browser cache. Every market's picture is fetched in the background shortly after
  start (two at a time, so a page asking for a picture never waits behind it); after
  the first run only new players' headshots are fetched. Files refresh after 30 days.
- **Advanced stats.** ESPN reads are kept across restarts in `data/espn_cache.json`:
  past seasons and award names for good (every franchise's history is filled in the
  background once a season), careers, stat pages and the season in progress until
  the next game settles (kickoff + 4h), and never longer than a day. The live parts
  (prices, the model) are rebuilt on every ask. In the browser, a panel opened again
  shows at once while a fresh copy loads behind it.
- **The site.** The app bundle is content-hashed and cached for a year; pictures and
  fonts for a week; pages are revalidated on every load. Everything but pictures is
  gzipped (the markets payload goes from ~470 KB to ~105 KB).

### Franchise model

```
FairValue = Base × (1 + form),   form capped at ±8%
form = record (±5%, weighted by games played) + point differential (±2%)
     + streak (±1%) + playoff seed (+1%, +1.5% for a #1 seed)
     + live win probability (±1%, only while a game is in progress)
```

The live win probability is the **Polymarket** moneyline price when it is fresh
(under 5 minutes old), falling back to ESPN's in-game model.

### Game odds from Polymarket and Kalshi

Every scores refresh also pulls Polymarket's open pro football game events from its public
market-data API (`gamma-api.polymarket.com`, series 12185). It matches them to
the ESPN schedule by kickoff time and team nicknames. Each game carries the
moneyline price for both teams, the home bid/ask, event volume and liquidity.
The Games page, the dashboard's "Up next" and the Trade page's matchup card show
them, and fall back to the spread-implied probability when Polymarket has no market.
Kalshi's pro football game series (`KXNFLGAME`) is pulled the same way, matched by team codes.

**Game pages.** Click any game card to open its market: scoreboard, a Polymarket ⇄ Kalshi
switch, both teams' win prices with bid/ask, a week of hourly price history, volume and
liquidity (or open interest), the spread and total ladders (the 8 lines nearest 50/50 with
a live bid), a side-by-side of Polymarket, Kalshi and the sportsbook spread, and links to
trade both franchises and their players here. The server proxies these reads
(`/api/game/{id}/markets?source=polymarket|kalshi`, cached 20s). It never places orders
on either venue; "Open on Polymarket/Kalshi" links out for that.

`Base` lives in `data/franchises.json`. It is seeded from the Forbes 2025 ranking
mapped onto the Forbes 2026 headlines (Cowboys $17B, ~$9.5B average, $8B floor). Edit
it to paste in real figures: the file is re-read on every full refresh. The Trade page
replays each team's season game by game, so you can see how its fair value got here.

### Player model — tracking market value

```
FairValue ($M) = APY × prime years × availability

ppg   = fantasy points per game (PPR for offense, IDP-style for defense),
        60% season / 40% last five games, shrunk toward the position median (2-game prior)
z     = (ppg − replacement) / (elite − replacement), clamped to [0, 1.25]
APY   = floor + (top − floor) · z^1.25        what the open market would pay per year
prime = Σ 0.9^t · age_curve(age + t), t = 0..9  flat to peak age, linear to zero at retirement
availability = 1.00 active · 0.95 Q · 0.85 D · 0.75 Out · 0.60 IR · 0.80 suspended
```

| | replacement ppg | elite ppg | APY floor → top | peak / retire |
|---|---|---|---|---|
| QB | 10 | 25 | $5M → $60M | 33 / 40 |
| RB | 6 | 24 | $1.5M → $20M | 27 / 33 |
| WR | 7 | 24 | $2M → $40M | 29 / 34 |
| TE | 5 | 16 | $1.5M → $20M | 29 / 35 |
| EDGE | 3.5 | 11 | $3M → $45M | 29 / 35 |
| DL | 2.5 | 9.5 | $2M → $36M | 29 / 34 |
| LB | 5 | 13.5 | $2M → $20M | 28 / 33 |
| CB | 3.5 | 9 | $2M → $30M | 28 / 33 |
| S | 4.5 | 11 | $2M → $20M | 29 / 34 |

Replacement and elite levels are calibrated on 2026 weeks 1–10 production. In a 3-4
defense the outside linebackers count as edge rushers and the ends plus nose tackle as DL. The UI
shows the full breakdown for every player: APY × prime years × availability, the
production score, and the last five games.

---

## Funding — premium over the blended oracle, hourly

```
F₈ₕ  = P̄ + clamp( r − P̄ , ±0.05% )
rate = clamp( 0.5 × F₈ₕ × 1h/8h , ±4% )            settled every hour for every market

P̄ = time-weighted impact premium over the oracle P (above) for the hour:
     ( max(0, impact bid − P) − max(0, P − impact ask) ) / P
r  = 0.01% per 8h (interest)
```

The rate is built the way Hyperliquid builds it, with the oracle above in place of
a spot index: the 8-hour rate is the premium plus an interest leg that the premium can override by at
most ±0.05%, settled hourly at half scale, with a hard cap of 4% an hour. Because the
oracle leans on the book only as far as its depth goes, a thin market's premium is
measured against fair value, and a deep market's against its own five-minute average.

| | Franchises | Players |
|---|---|---|
| Interval | 1 hour | 1 hour |
| Depth for half the book weight (D½) | $1M | $100K |
| Book weight w | 0.05 … 0.95 | 0.05 … 0.95 |
| Oracle bound | fair value ± 35% | fair value ± 35% |

Injuries, game days and position volatility no longer touch funding; they still set
leverage and the house market maker's spreads. Longs pay shorts when the rate is
positive. Funding is zero-sum: every payment lands in the other side's account, and
the rounding residue goes to the insurance fund. The Trade page's **Funding anatomy**
panel shows I, E, w, the oracle and each leg of the rate live.

---

## Look

Teams appear as colour badges with their abbreviation, and players as initials in
their team's colours. The **Logos & photos** switch in the top bar swaps in the
real team logos and ESPN headshots. It is off by default and remembered per browser.

## Liquidity

- **House market maker.** Quotes an 8-level ladder on every market around
  `0.25·fair + 0.45·index + 0.30·mark`, widening for volatile positions,
  injuries and game days, and skewing against its own inventory.
- **Bot swarm.** 200 traders with fixed styles: *value* (trades toward the oracle's
  fair value), *momentum*, *fader*, *noise*, *maker* and *whale*. They make the
  market move and give funding something to price. Toggle both in the admin console.
- **Coverage sweep (test traffic).** While the swarm is on, a sweep walks all 576
  markets in symbol order so each one trades about once a minute: a random bot takes
  a small position leaning toward fair value and holds it 5–20 minutes. Every market
  shows volume, candles, open interest and funding flows.
- **Quoting swarm.** 1,000 bots with $100,000 each make two-sided markets, about eight
  markets apiece, dealt so every market has ten or more independent quoters (about
  fourteen on average). Each bot draws its own logic from one of ten families —
  *anchor*, *index*, *tape*, *momentum*, *reversion*, *hawk*, *deep*, *scalper*,
  *gameday*, *arb* — and its own numbers inside it: how it values the market (a blend
  of fair value, index and mark), half-spread, how much injuries and game days widen
  it, levels and spacing, size, inventory cap and skew, trend lean, whether it takes
  mispriced quotes, and how often it refreshes. Quotes are post-only, so the swarm
  makes; at most 160 bots take a turn in any engine second.
- **Master desks.** Twelve $25M accounts price every market from game performance,
  each with its own model: *recency* (last five games against the season), *season*,
  *ceiling* (elite production, point differential), *health* (the injury report),
  *streak*, *win probability* (live and season), *blend* and *contrarian* (fades hot
  streaks). A desk's price stays within 15% of the oracle's. Each turn it takes
  liquidity in the markets it disagrees with most — an IOC at its own price, sized to
  the gap and capped by inventory — then rests a heavy ladder around its number.
  This is what moves prices after a game.
- **Account tiers.** By account id, so a bot keeps its tier: quoting bots run $100K, 30%
  $1M, 10% $10M and 3% $100M; trader bots (200 of them) run $150K, 12% $1M and 3% $10M; the
  four oldest master desks run $100M with three times the size. A bot sizes from its own
  equity up to $100K and with the 0.7 power of the rest beyond it, so a $100M book quotes
  about 126 times a $100K one, and no trader-bot order exceeds $400K notional. The
  coverage sweep trades every market every 20 seconds. Each quoting bot also has its own
  aggression: on a turn it may cross the spread toward the side its fair value leans, and
  it always takes a quote its fair value sits through — most of the swarm's fills.
- **Live order flow.** The book streams every add, cancel and fill (with who placed it:
  house, bot, master or trader, never which account) to the millisecond, with the
  depth, ten times a second; each level's depth bar grows or shrinks in place as its size changes.

## Liquidations

A sweep runs every second. Any account whose equity falls below maintenance
has its orders cancelled and every position closed at mark. The insurance fund
takes the positions over and works them back into the book in 25% slices, no
more than 2% from mark. Bad debt comes out of the insurance fund, so balances
never go negative.

---

## Layout

```
engine/   price-time-priority order book (Rust)
server/   axum gateway + exchange
  exchange.rs  accounts, cross margin, orders, settlement, liquidations, funding
  market.rs    per-market mark, index, candles, funding legs
  valuation.rs franchise + player models (pure, unit-tested)
  feed.rs      ESPN client, parsing, starter selection, disk cache
  espncache.rs ESPN reads kept across restarts (history, careers, stat pages)
  imgcache.rs  logos and headshots, fetched once and served from /img/
  sim.rs       house market maker + bot swarm
  stats.rs     a player's advanced stats (ESPN career, game log, splits, value by season)
  teamstats.rs a franchise's seasons since 2002, playoff runs, titles, roster peaks and awards
  persist.rs   atomic JSON snapshots
  api.rs       REST + WebSocket
ui/       React 19 + Vite + jotai + lightweight-charts
data/     franchises.json (editable base valuations); feed caches, pictures and state
          are written here at run time
```

## API

```http
POST /api/register  /api/login  /api/logout        GET /api/me
POST /api/waitlist  {"email": "…"}  → saved once to data/waitlist.json
GET  /api/markets   /api/market/{SYM}   /api/candles?market=&tf=   /api/sparklines
POST /api/orders    /api/cancel   /api/cancel_all   /api/close   /api/leverage
GET  /api/games     /api/game/{id}   /api/game/{id}/markets?source=polymarket|kalshi
GET  /api/teams     /api/leaderboard  /api/funding
GET  /api/player/{SYM}/stats   /api/team/{SYM}/stats      advanced stats (ESPN, cached)
GET  /img/…           cached ESPN pictures: team logos and player headshots
GET  /ws?token=     → markets + your account every second; send {"sub":"KC"} for a live book
```

```json
{ "market": "MAHOMES", "side": "buy", "type": "limit", "price": "151.50",
  "qty": "20", "tif": "gtc", "postOnly": false, "reduceOnly": false }
```

## Not included

Real money, on-chain custody and state roots (private-perps has them; play money
doesn't need them), isolated margin, stop orders, other leagues. The market list
is keyed by kind and team, so the NBA and others can be added next to football.

Game data comes from ESPN's public JSON endpoints, which are unofficial and can
change without notice. If they fail, the venue keeps running on the cached pull.
