//! Price-time priority limit order book.
//!
//! The book only knows about resting liquidity. Everything that needs account
//! context (margin, reduce-only, self-trade prevention policy, fees) lives in
//! the exchange layer, which asks the book three questions: what would cross
//! (`crossing_ids`, `available`), take it (`take`), and rest the remainder
//! (`insert`). Every incoming order carries a limit price — market orders get
//! a protective band price from the caller — so the book never sweeps blind.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }

    /// +1 for buys, -1 for sells: the sign a fill adds to a position.
    pub fn sign(self) -> Decimal {
        match self {
            Side::Buy => Decimal::ONE,
            Side::Sell => Decimal::NEGATIVE_ONE,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Side::Buy => "buy",
            Side::Sell => "sell",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Order {
    pub id: u64,
    pub account: i64,
    pub side: Side,
    pub price: Decimal,
    /// original size
    pub qty: Decimal,
    /// unfilled size still resting
    pub remaining: Decimal,
    pub ts: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub maker_id: u64,
    pub maker_account: i64,
    pub maker_side: Side,
    pub price: Decimal,
    pub qty: Decimal,
    /// what is left on the maker order after this match (0 = fully filled)
    pub maker_remaining: Decimal,
}

#[derive(Default, Clone, Debug)]
pub struct Book {
    bids: BTreeMap<Decimal, VecDeque<u64>>,
    asks: BTreeMap<Decimal, VecDeque<u64>>,
    orders: HashMap<u64, Order>,
}

fn crosses(incoming: Side, limit: Decimal, resting_px: Decimal) -> bool {
    match incoming {
        Side::Buy => resting_px <= limit,
        Side::Sell => resting_px >= limit,
    }
}

impl Book {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild a book from persisted orders. Time priority is restored from
    /// (ts, id), which is the order they were originally accepted in.
    pub fn from_orders(mut orders: Vec<Order>) -> Self {
        orders.sort_by_key(|o| (o.ts, o.id));
        let mut b = Book::new();
        for o in orders {
            if o.remaining > Decimal::ZERO {
                b.insert(o);
            }
        }
        b
    }

    fn side_mut(&mut self, side: Side) -> &mut BTreeMap<Decimal, VecDeque<u64>> {
        match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        }
    }

    pub fn insert(&mut self, order: Order) {
        self.side_mut(order.side)
            .entry(order.price)
            .or_default()
            .push_back(order.id);
        self.orders.insert(order.id, order);
    }

    pub fn cancel(&mut self, id: u64) -> Option<Order> {
        let order = self.orders.remove(&id)?;
        let levels = self.side_mut(order.side);
        if let Some(q) = levels.get_mut(&order.price) {
            q.retain(|x| *x != id);
            if q.is_empty() {
                levels.remove(&order.price);
            }
        }
        Some(order)
    }

    pub fn get(&self, id: u64) -> Option<&Order> {
        self.orders.get(&id)
    }

    pub fn orders(&self) -> impl Iterator<Item = &Order> {
        self.orders.values()
    }

    pub fn len(&self) -> usize {
        self.orders.len()
    }

    pub fn is_empty(&self) -> bool {
        self.orders.is_empty()
    }

    pub fn best_bid(&self) -> Option<Decimal> {
        self.bids.keys().next_back().copied()
    }

    pub fn best_ask(&self) -> Option<Decimal> {
        self.asks.keys().next().copied()
    }

    /// Aggregated depth: bids best-first (descending), asks best-first
    /// (ascending), at most `levels` price levels per side.
    pub fn depth(&self, levels: usize) -> (Vec<(Decimal, Decimal)>, Vec<(Decimal, Decimal)>) {
        let agg = |ids: &VecDeque<u64>| -> Decimal {
            ids.iter()
                .filter_map(|id| self.orders.get(id))
                .map(|o| o.remaining)
                .sum()
        };
        let bids = self
            .bids
            .iter()
            .rev()
            .take(levels)
            .map(|(p, ids)| (*p, agg(ids)))
            .collect();
        let asks = self
            .asks
            .iter()
            .take(levels)
            .map(|(p, ids)| (*p, agg(ids)))
            .collect();
        (bids, asks)
    }

    /// Resting orders that an incoming order would trade against, best price
    /// first, FIFO within a level.
    fn crossing_iter(&self, incoming: Side, limit: Decimal) -> Vec<u64> {
        let mut out = Vec::new();
        match incoming {
            Side::Buy => {
                for (px, ids) in self.asks.iter() {
                    if !crosses(incoming, limit, *px) {
                        break;
                    }
                    out.extend(ids.iter().copied());
                }
            }
            Side::Sell => {
                for (px, ids) in self.bids.iter().rev() {
                    if !crosses(incoming, limit, *px) {
                        break;
                    }
                    out.extend(ids.iter().copied());
                }
            }
        }
        out
    }

    /// Ids of `account`'s own resting orders an incoming order would cross —
    /// the exchange cancels these first (self-trade prevention).
    pub fn crossing_ids(&self, account: i64, incoming: Side, limit: Decimal) -> Vec<u64> {
        self.crossing_iter(incoming, limit)
            .into_iter()
            .filter(|id| self.orders.get(id).map(|o| o.account == account).unwrap_or(false))
            .collect()
    }

    /// Quantity available to an incoming order at or better than `limit`.
    pub fn available(&self, incoming: Side, limit: Decimal) -> Decimal {
        self.crossing_iter(incoming, limit)
            .iter()
            .filter_map(|id| self.orders.get(id))
            .map(|o| o.remaining)
            .sum()
    }

    /// Average price for taking `qty` from the side an incoming order would
    /// hit, walking at most to `limit`. Returns (filled, avg_price).
    pub fn sweep_price(&self, incoming: Side, limit: Decimal, qty: Decimal) -> (Decimal, Option<Decimal>) {
        let mut left = qty;
        let mut notional = Decimal::ZERO;
        let mut filled = Decimal::ZERO;
        for id in self.crossing_iter(incoming, limit) {
            if left <= Decimal::ZERO {
                break;
            }
            if let Some(o) = self.orders.get(&id) {
                let take = left.min(o.remaining);
                notional += take * o.price;
                filled += take;
                left -= take;
            }
        }
        let avg = if filled > Decimal::ZERO { Some(notional / filled) } else { None };
        (filled, avg)
    }

    /// Match an incoming order against resting liquidity. Trades happen at
    /// the resting (maker) price. Returns the matches in execution order;
    /// the unfilled remainder is `qty - Σ match.qty`.
    pub fn take(&mut self, incoming: Side, limit: Decimal, qty: Decimal) -> Vec<Match> {
        let mut left = qty;
        let mut matches = Vec::new();
        while left > Decimal::ZERO {
            let best = match incoming {
                Side::Buy => self.best_ask(),
                Side::Sell => self.best_bid(),
            };
            let Some(px) = best else { break };
            if !crosses(incoming, limit, px) {
                break;
            }
            let levels = self.side_mut(incoming.opposite());
            let queue = levels.get_mut(&px).expect("level exists");
            let Some(&maker_id) = queue.front() else {
                levels.remove(&px);
                continue;
            };
            let maker = self.orders.get_mut(&maker_id).expect("order exists");
            let fill = left.min(maker.remaining);
            maker.remaining -= fill;
            left -= fill;
            matches.push(Match {
                maker_id,
                maker_account: maker.account,
                maker_side: maker.side,
                price: px,
                qty: fill,
                maker_remaining: maker.remaining,
            });
            if maker.remaining <= Decimal::ZERO {
                self.orders.remove(&maker_id);
                let levels = self.side_mut(incoming.opposite());
                if let Some(q) = levels.get_mut(&px) {
                    q.pop_front();
                    if q.is_empty() {
                        levels.remove(&px);
                    }
                }
            }
        }
        matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn o(id: u64, account: i64, side: Side, price: Decimal, qty: Decimal) -> Order {
        Order { id, account, side, price, qty, remaining: qty, ts: id as i64 }
    }

    #[test]
    fn price_then_time_priority() {
        let mut b = Book::new();
        b.insert(o(1, 1, Side::Sell, dec!(101), dec!(5)));
        b.insert(o(2, 2, Side::Sell, dec!(100), dec!(5)));
        b.insert(o(3, 3, Side::Sell, dec!(100), dec!(5)));
        let m = b.take(Side::Buy, dec!(101), dec!(12));
        assert_eq!(m.len(), 3);
        assert_eq!((m[0].maker_id, m[0].price, m[0].qty), (2, dec!(100), dec!(5)));
        assert_eq!((m[1].maker_id, m[1].price, m[1].qty), (3, dec!(100), dec!(5)));
        assert_eq!((m[2].maker_id, m[2].price, m[2].qty), (1, dec!(101), dec!(2)));
        assert_eq!(b.get(1).unwrap().remaining, dec!(3));
        assert_eq!(b.best_ask(), Some(dec!(101)));
    }

    #[test]
    fn limit_stops_the_sweep() {
        let mut b = Book::new();
        b.insert(o(1, 1, Side::Buy, dec!(99), dec!(5)));
        b.insert(o(2, 1, Side::Buy, dec!(98), dec!(5)));
        let m = b.take(Side::Sell, dec!(99), dec!(8));
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].qty, dec!(5));
        assert_eq!(b.best_bid(), Some(dec!(98)));
    }

    #[test]
    fn cancel_and_depth() {
        let mut b = Book::new();
        b.insert(o(1, 1, Side::Buy, dec!(10), dec!(1)));
        b.insert(o(2, 2, Side::Buy, dec!(10), dec!(2)));
        b.insert(o(3, 2, Side::Sell, dec!(11), dec!(4)));
        let (bids, asks) = b.depth(5);
        assert_eq!(bids, vec![(dec!(10), dec!(3))]);
        assert_eq!(asks, vec![(dec!(11), dec!(4))]);
        b.cancel(1).unwrap();
        assert_eq!(b.depth(5).0, vec![(dec!(10), dec!(2))]);
        b.cancel(2).unwrap();
        assert_eq!(b.best_bid(), None);
    }

    #[test]
    fn crossing_ids_and_available() {
        let mut b = Book::new();
        b.insert(o(1, 7, Side::Sell, dec!(100), dec!(1)));
        b.insert(o(2, 8, Side::Sell, dec!(100.5), dec!(2)));
        b.insert(o(3, 7, Side::Sell, dec!(103), dec!(2)));
        assert_eq!(b.crossing_ids(7, Side::Buy, dec!(101)), vec![1]);
        assert_eq!(b.available(Side::Buy, dec!(101)), dec!(3));
        let (filled, avg) = b.sweep_price(Side::Buy, dec!(200), dec!(2));
        assert_eq!(filled, dec!(2));
        assert_eq!(avg, Some(dec!(100.25)));
    }

    #[test]
    fn rebuild_preserves_fifo() {
        let orders = vec![o(5, 2, Side::Sell, dec!(50), dec!(1)), o(4, 1, Side::Sell, dec!(50), dec!(1))];
        let mut b = Book::from_orders(orders);
        let m = b.take(Side::Buy, dec!(50), dec!(1));
        assert_eq!(m[0].maker_id, 4);
    }
}
