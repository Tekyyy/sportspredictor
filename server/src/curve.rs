//! The desk's curve: a virtual constant-product market maker (x·y = k) for one market.
//!
//! The curve sets the desk's price from what the desk holds. When the desk is flat, its price
//! is the peg. Every contract a trader buys from the desk leaves it shorter and moves the price
//! up; every contract a trader sells moves it down. The price depends only on the desk's
//! position, so a buy followed by the matching sell puts the price back where it was, and the
//! desk keeps the spread on both trades.
//!
//! With depth B₀ (virtual contracts) and the desk's position p (positive when long):
//!
//! ```text
//! price(p) = peg · (B₀ / (B₀ + p))²
//! ```
//!
//! A trade pays the curve's average price over the move it causes. Nothing is pooled: the
//! curve is virtual, and the desk's capital limits still decide how far it may run.
//!
//! A re-peg moves the whole curve to a new price at the desk's position, for news (today the
//! model value; later outside data). It is the one place an outside price enters.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Curve {
    /// the price when the desk is flat
    pub peg: f64,
    /// B₀: virtual contracts; the deeper, the less a trade moves the price
    pub depth: f64,
    /// the model value the curve last followed
    pub model_ref: f64,
    /// bumped by every re-peg, so a quote priced on the old curve can be voided
    pub gen: u64,
}

/// the peg that puts the price at desk position `p` at `price`, or None if the curve ends before `p`
fn peg_for(price: f64, p: f64, depth: f64) -> Option<f64> {
    let peg = price * ((depth + p) / depth).powi(2);
    (depth > 0.0 && depth + p > 0.0 && peg.is_finite() && peg > 0.0).then_some(peg)
}

impl Curve {
    /// A curve whose price at desk position `p` is `price`.
    pub fn priced_at(price: f64, p: f64, depth: f64, model: f64) -> Curve {
        Curve { peg: peg_for(price, p, depth).unwrap_or(0.0), depth, model_ref: model, gen: 0 }
    }

    /// The curve's price with the desk at position `p`; None past the end of the curve.
    pub fn price(&self, p: f64) -> Option<f64> {
        let b = self.depth;
        if !(b > 0.0 && self.peg > 0.0 && b + p > 0.0) {
            return None;
        }
        let px = self.peg * (b / (b + p)).powi(2);
        px.is_finite().then_some(px)
    }

    /// The average price a trader pays to buy `q` from the desk at position `p` (the desk goes
    /// to p − q).
    pub fn avg_buy(&self, p: f64, q: f64) -> Option<f64> {
        let b = self.depth;
        if !(b > 0.0 && self.peg > 0.0 && b + p > 0.0 && b + p - q > 0.0) {
            return None;
        }
        let px = self.peg * b * b / ((b + p) * (b + p - q));
        px.is_finite().then_some(px)
    }

    /// The average price a trader gets selling `q` to the desk at position `p` (the desk goes
    /// to p + q).
    pub fn avg_sell(&self, p: f64, q: f64) -> Option<f64> {
        let b = self.depth;
        if !(b > 0.0 && self.peg > 0.0 && b + p > 0.0 && b + p + q > 0.0) {
            return None;
        }
        let px = self.peg * b * b / ((b + p) * (b + p + q));
        px.is_finite().then_some(px)
    }

    /// The depth at which a desk long `reach` contracts sits `mv` below the peg (and, near
    /// enough, a desk short `reach` sits `mv` above it).
    pub fn depth_for(reach: f64, mv: f64) -> f64 {
        let r = if reach.is_finite() { reach.max(1.0) } else { 1.0 };
        let mv = if mv.is_finite() { mv.clamp(1e-6, 0.5) } else { 0.01 };
        let s = (1.0 - mv).sqrt();
        r * s / (1.0 - s)
    }

    /// Move the curve so its price at desk position `p` is `target`, with a new depth. Returns
    /// how far the price at `p` moved (0 when it had none). A target or depth that can't price
    /// `p` leaves the curve as it was.
    pub fn repeg(&mut self, p: f64, target: f64, depth: f64) -> f64 {
        let Some(peg) = peg_for(target, p, depth) else { return 0.0 };
        let old = self.price(p);
        self.depth = depth;
        self.peg = peg;
        self.gen += 1;
        old.map_or(0.0, |o| target - o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_is_the_peg() {
        let c = Curve::priced_at(100.0, 0.0, 1000.0, 100.0);
        assert_eq!(c.price(0.0), Some(100.0));
        assert_eq!(c.peg, 100.0);
    }

    #[test]
    fn buying_costs_more_selling_gets_less_and_the_average_is_the_geometric_mean() {
        let c = Curve::priced_at(100.0, 0.0, 1000.0, 100.0);
        let (b, s) = (c.avg_buy(0.0, 10.0).unwrap(), c.avg_sell(0.0, 10.0).unwrap());
        assert!(s < 100.0 && 100.0 < b);
        assert!((b * b - c.price(0.0).unwrap() * c.price(-10.0).unwrap()).abs() < 1e-9);
    }

    #[test]
    fn the_whole_reach_moves_the_price_by_the_set_share() {
        let d = Curve::depth_for(20.0, 0.01);
        let c = Curve::priced_at(100.0, 0.0, d, 100.0);
        assert!((c.price(20.0).unwrap() / 100.0 - 0.99).abs() < 1e-12);
    }

    #[test]
    fn priced_at_a_position_holds_there() {
        let c = Curve::priced_at(50.0, -7.0, 900.0, 50.0);
        assert!((c.price(-7.0).unwrap() - 50.0).abs() < 1e-12);
    }

    #[test]
    fn repeg_moves_the_price_at_the_position_and_counts() {
        let mut c = Curve::priced_at(100.0, 5.0, 1000.0, 100.0);
        let moved = c.repeg(5.0, 110.0, 800.0);
        assert!((c.price(5.0).unwrap() - 110.0).abs() < 1e-9);
        assert!((moved - 10.0).abs() < 1e-9);
        assert_eq!((c.gen, c.depth), (1, 800.0));
    }

    #[test]
    fn no_price_past_the_end_of_the_curve() {
        let c = Curve::priced_at(100.0, 0.0, 10.0, 100.0);
        assert_eq!(c.avg_buy(0.0, 10.0), None);
        assert_eq!(c.price(-10.0), None);
        assert_eq!(Curve::default().price(0.0), None);
    }
}
