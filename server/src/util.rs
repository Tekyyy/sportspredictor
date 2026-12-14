use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use rust_decimal::Decimal;

pub fn now_ts() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn f2d(v: f64) -> Decimal {
    Decimal::from_f64(if v.is_finite() { v } else { 0.0 }).unwrap_or_default()
}

pub fn d2f(v: Decimal) -> f64 {
    v.to_f64().unwrap_or(0.0)
}

/// Round to a tick: down for bids, up for asks, nearest otherwise.
pub fn to_tick(px: f64, tick: Decimal, mode: Round) -> Decimal {
    let t = d2f(tick);
    let n = px / t;
    let n = match mode {
        Round::Down => n.floor(),
        Round::Up => n.ceil(),
        Round::Nearest => n.round(),
    };
    (f2d(n) * tick).normalize().max(tick)
}

#[derive(Clone, Copy)]
pub enum Round {
    Down,
    Up,
    Nearest,
}

pub fn random_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}


/// Latin letters without their accents ("Mbappé" → "Mbappe", "Muñoz" → "Munoz"), for symbols.
pub fn fold_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let lower = c.is_lowercase();
        let base = match c.to_lowercase().next().unwrap_or(c) {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => "a",
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => "i",
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ő' => "o",
            'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => "u",
            'ñ' | 'ń' | 'ň' => "n",
            'ç' | 'ć' | 'č' => "c",
            'ý' | 'ÿ' => "y",
            'š' | 'ś' | 'ş' | 'ș' => "s",
            'ž' | 'ź' | 'ż' => "z",
            'ł' => "l",
            'ğ' => "g",
            'đ' | 'ď' => "d",
            'ř' => "r",
            'ť' | 'ț' => "t",
            'ß' => "ss",
            'æ' => "ae",
            'œ' => "oe",
            _ => {
                out.push(c);
                continue;
            }
        };
        out.push_str(&if lower { base.to_string() } else { base.to_uppercase() });
    }
    out
}

/// Whether a piece of text names the league as a word of its own.
pub fn names_league(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "NFL")
}

/// Text from ESPN with the league's name taken out: the site names teams and franchises,
/// never the league. A title loses the word ("NFL MVP" -> "MVP", "Walter Payton NFL Man of
/// the Year" -> "Walter Payton Man of the Year"); prose gets "the league" ("the NFL fined
/// him" -> "the league fined him", "NFL's" -> "the league's").
pub fn no_league(s: &str) -> String {
    const NAME: &str = "NFL";
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(NAME) {
        let (before, after) = (&rest[..i], &rest[i + NAME.len()..]);
        if word(before.chars().last()) || word(after.chars().next()) {
            // part of another word or code (a ticker such as KXNFLGAME)
            out.push_str(&rest[..i + NAME.len()]);
            rest = after;
            continue;
        }
        out.push_str(before);
        let at_start = out.trim_end().is_empty();
        let after_the = out.trim_end().to_lowercase().ends_with("the") && out.ends_with(' ');
        let mut next = after;
        if let Some(tail) = after.strip_prefix("'s").or_else(|| after.strip_prefix("\u{2019}s")) {
            out.push_str(if after_the { "league's" } else if at_start { "The league's" } else { "the league's" });
            next = tail;
        } else if !after_the && after.strip_prefix(' ').and_then(|t| t.chars().next()).is_some_and(|c| c.is_uppercase()) {
            // a title: drop the name and the space after it
            next = &after[1..];
        } else if after_the {
            out.push_str("league");
        } else {
            out.push_str(if at_start { "League" } else { "league" });
        }
        rest = next;
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{fold_ascii, no_league};

    #[test]
    fn accents_fold_for_symbols() {
        assert_eq!(fold_ascii("Kylian Mbappé"), "Kylian Mbappe");
        assert_eq!(fold_ascii("Vinícius Júnior Muñoz Güler ŁÓDŹ"), "Vinicius Junior Munoz Guler LODZ");
    }

    #[test]
    fn the_league_is_never_named() {
        assert_eq!(no_league("NFL MVP"), "MVP");
        assert_eq!(no_league("Walter Payton NFL Man of the Year"), "Walter Payton Man of the Year");
        assert_eq!(no_league("AP NFL Offensive Player of the Year"), "AP Offensive Player of the Year");
        assert_eq!(no_league("The NFL fined him $10,000."), "The league fined him $10,000.");
        assert_eq!(no_league("Suspended by the NFL for two games"), "Suspended by the league for two games");
        assert_eq!(no_league("NFL's top rusher"), "The league's top rusher");
        assert_eq!(no_league("leads the NFL's defenses"), "leads the league's defenses");
        assert_eq!(no_league("tied for the most sacks in NFL history"), "tied for the most sacks in league history");
        assert_eq!(no_league("KXNFLGAME-26NOV22ARIKC"), "KXNFLGAME-26NOV22ARIKC");
        assert_eq!(no_league("Questionable (ankle)"), "Questionable (ankle)");
    }
}
