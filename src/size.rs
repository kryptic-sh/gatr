//! A job's size, which says what it costs the machine, and the lanes the
//! sized jobs run in.

use std::fmt;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// What a job costs (`gatr job --size`), recorded in its entry and ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Size {
    /// A formatter, a docs change and the like: any number run at once.
    Small,
    /// A linter, a build of one package and the like.
    #[default]
    Medium,
    /// A full test suite, a workspace build and the like.
    Large,
}

impl Size {
    /// The lane jobs of this size run in: small ones run in none.
    pub fn lane(self) -> Option<Lane> {
        match self {
            Self::Small => None,
            Self::Medium => Some(Lane::Medium),
            Self::Large => Some(Lane::Large),
        }
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        })
    }
}

/// A lane: jobs of one size, with a limit on how many run at once and a
/// first-come queue of their own (see `budget.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Medium,
    Large,
}

impl fmt::Display for Lane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Medium => "medium",
            Self::Large => "large",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_recorded_under_the_name_it_prints() {
        for size in Size::value_variants() {
            assert_eq!(
                serde_json::to_value(size).unwrap(),
                size.to_string().as_str()
            );
            let on_the_command_line = size.to_possible_value().unwrap();
            assert_eq!(on_the_command_line.get_name(), size.to_string());
        }
    }
}
