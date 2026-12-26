//! What a job takes of the machine's graphics cards (`gatr job --gpu`), and
//! which jobs therefore cannot run at once. Whose turn it is for a card is
//! `turns.rs`'s to say.
//!
//! A card is only a name that the jobs of a machine agree on: `gatr` cannot
//! tell which card a command uses, nor that two names mean the same one.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// What a job marked as GPU work takes, recorded in its entry and ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Gpu {
    /// Every card: no other GPU job runs beside it.
    Every,
    /// One card: it runs beside jobs that take others.
    Card(CardName),
}

impl Gpu {
    /// Whether a job that takes this and one that takes `other` must not run
    /// at once.
    pub fn conflicts_with(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Every, _) | (_, Self::Every) => true,
            (Self::Card(one), Self::Card(another)) => one == another,
        }
    }

    /// Whether this covers all that `other` takes.
    pub fn covers(&self, other: &Self) -> bool {
        *self == Self::Every || self == other
    }

    /// The option that asks for it, for messages.
    pub fn flag(&self) -> String {
        match self {
            Self::Every => "--gpu".to_owned(),
            Self::Card(name) => format!("--gpu={name}"),
        }
    }
}

/// The value of `--gpu`: without a name, every card.
impl From<Option<CardName>> for Gpu {
    fn from(name: Option<CardName>) -> Self {
        name.map_or(Self::Every, Self::Card)
    }
}

impl fmt::Display for Gpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Every => f.write_str("every card"),
            Self::Card(name) => write!(f, "card {name}"),
        }
    }
}

/// The most characters a [`CardName`] may have: room for the longest names in
/// use, such as `GPU-` and a UUID.
const CARD_NAME_MAX_CHARS: usize = 64;

/// The name of one card: ASCII letters, digits and `._-:`, so that two names
/// that look alike are alike. Names are compared without regard to case, so it
/// is kept in lower case, also as it is read from a record.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CardName(String);

impl FromStr for CardName {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if name.is_empty() {
            return Err("name a card, or leave out the `=` for every card".to_owned());
        }
        let plain = |c: char| c.is_ascii_alphanumeric() || "._-:".contains(c);
        if name.chars().count() > CARD_NAME_MAX_CHARS || !name.chars().all(plain) {
            return Err(format!(
                "the name of a card is at most {CARD_NAME_MAX_CHARS} characters, \
                 each an ASCII letter, a digit, `.`, `_`, `-` or `:`"
            ));
        }
        Ok(Self(name.to_ascii_lowercase()))
    }
}

impl TryFrom<String> for CardName {
    type Error = String;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        name.parse()
    }
}

impl From<CardName> for String {
    fn from(name: CardName) -> Self {
        name.0
    }
}

impl fmt::Display for CardName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(name: &str) -> Gpu {
        Gpu::Card(name.parse().unwrap())
    }

    #[test]
    fn a_card_is_shared_with_neither_its_own_name_nor_every_card() {
        for (one, another, conflict) in [
            (Gpu::Every, Gpu::Every, true),
            (Gpu::Every, card("a"), true),
            (card("a"), card("a"), true),
            (card("Vulkan0"), card("vulkan0"), true),
            (card("a"), card("b"), false),
        ] {
            assert_eq!(one.conflicts_with(&another), conflict, "{one}, {another}");
            assert_eq!(another.conflicts_with(&one), conflict, "{another}, {one}");
        }
    }

    #[test]
    fn a_job_covers_what_it_holds_and_no_more() {
        for (held, wanted, covered) in [
            (Gpu::Every, Gpu::Every, true),
            (Gpu::Every, card("a"), true),
            (card("a"), card("A"), true),
            (card("a"), card("b"), false),
            (card("a"), Gpu::Every, false),
        ] {
            assert_eq!(held.covers(&wanted), covered, "{held} for {wanted}");
        }
    }

    #[test]
    fn what_a_job_takes_reads_back_from_its_json() {
        for (gpu, json) in [
            (Gpu::Every, r#""every""#),
            // A card may have any name.
            (card("Every"), r#"{"card":"every"}"#),
        ] {
            assert_eq!(serde_json::to_string(&gpu).unwrap(), json);
            assert_eq!(serde_json::from_str::<Gpu>(json).unwrap(), gpu);
        }
        let read = |json| serde_json::from_str::<Gpu>(json);
        assert_eq!(read(r#"{"card":"A"}"#).unwrap(), card("a"));
        for damaged in [
            r#"{"card":""}"#,
            r#"{"card":"a "}"#,
            r#""some""#,
            "null",
            "true",
        ] {
            assert!(read(damaged).is_err(), "{damaged}");
        }
    }

    #[test]
    fn a_card_has_a_short_plain_name() {
        let longest = "a".repeat(CARD_NAME_MAX_CHARS);
        for name in ["0", "Vulkan0", "cuda:1", "0000:01:00.0", "a_b-c", &longest] {
            assert_eq!(
                card(name).to_string(),
                format!("card {}", name.to_lowercase())
            );
        }
        // What looks like `a`, two cards at once, and what case folding or
        // composing would make alike.
        let long = format!("{longest}a");
        for name in [
            "",
            " ",
            "a ",
            " a",
            "a\t",
            "a\x07",
            "a\u{202e}",
            "a\u{200b}",
            "a,b",
            "a b",
            "é",
            "e\u{301}",
            "ß",
            &long,
        ] {
            assert!(name.parse::<CardName>().is_err(), "{name:?}");
        }
    }

    #[test]
    fn a_flag_asks_for_what_it_stands_for() {
        assert_eq!(card("A").flag(), "--gpu=a");
        assert_eq!(Gpu::Every.flag(), "--gpu");
    }
}
