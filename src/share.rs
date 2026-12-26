//! How the machine's CPUs are divided between the desktop and the jobs of
//! each size: how many each part has, which ones they are, and the
//! parallelism a job's share comes to. The default limits (`budget.rs`)
//! follow from the same counts.

use crate::size::Lane;
#[cfg(any(not(target_os = "macos"), test))]
use crate::size::Size;

/// The desktop's part of the CPUs: one in this many, rounded down.
const CPUS_PER_DESKTOP_CPU: usize = 16;

/// The least CPUs the desktop's part is.
const DESKTOP_MIN_CPUS: usize = 1;

/// The CPUs set aside for the small jobs, all of them together.
const SMALL_CPUS: usize = 2;

/// The least CPUs medium and large jobs may be left with for any to be set
/// aside from them.
const SHARED_MIN_CPUS: usize = 6;

/// The parallelism a small job's command is capped at.
pub const SMALL_PARALLELISM: usize = 1;

/// The least CPUs a job of `lane` is meant to have.
pub fn least_cpus(lane: Lane) -> usize {
    match lane {
        Lane::Medium => 2,
        Lane::Large => 4,
    }
}

/// What a job of `lane` counts for as the shared CPUs are divided.
pub fn weight(lane: Lane) -> usize {
    match lane {
        Lane::Medium => 1,
        Lane::Large => 2,
    }
}

/// How many of `cpus` logical CPUs the medium and large jobs share: all but
/// the desktop's and the small jobs', or all of them where that would leave
/// fewer than [`SHARED_MIN_CPUS`].
pub fn shared_cpus(cpus: usize) -> usize {
    let desktop = (cpus / CPUS_PER_DESKTOP_CPU).max(DESKTOP_MIN_CPUS);
    cpus.checked_sub(desktop + SMALL_CPUS)
        .filter(|&shared| shared >= SHARED_MIN_CPUS)
        .unwrap_or(cpus)
}

/// The parallelism of a job of `lane` on `cpus` logical CPUs: its share by
/// [`weight`] of the [`shared_cpus`], rounded down, where the jobs sharing
/// them weigh `total`, this one included; at least its [`least_cpus`], where
/// there are as many.
pub fn parallelism(lane: Lane, cpus: usize, total: usize) -> usize {
    let shared = shared_cpus(cpus).max(1);
    let own = weight(lane);
    (shared * own / total.max(own)).clamp(least_cpus(lane).min(shared), shared)
}

/// The `n` highest of `cpus` (ascending), so every job gets the same ones.
#[cfg(any(not(target_os = "macos"), test))]
pub fn highest(cpus: &[usize], n: usize) -> &[usize] {
    &cpus[cpus.len().saturating_sub(n)..]
}

/// The CPUs a job of `size` runs on, of the `cpus` (ascending) its `gatr`
/// may use: the [`SMALL_CPUS`] highest for a small one, and for the others
/// the [`shared_cpus`], which leave out those and the desktop's.
///
/// The desktop keeps the lowest CPUs, by whole cores: `siblings` names the
/// logical CPUs of a CPU's core, and a core's second one is kept before the
/// next core's first, since a CPU whose sibling runs a build is only half
/// free. The lowest, as the small jobs and low compute mode have the highest,
/// and as Intel's hybrid processors number their fast cores first.
#[cfg(any(not(target_os = "macos"), test))]
pub fn cpus_of(size: Size, cpus: &[usize], siblings: impl Fn(usize) -> Vec<usize>) -> Vec<usize> {
    let shared = shared_cpus(cpus.len());
    match size {
        Size::Small => highest(cpus, SMALL_CPUS).to_vec(),
        // Nothing is set aside.
        Size::Medium | Size::Large if shared == cpus.len() => cpus.to_vec(),
        Size::Medium | Size::Large => {
            let rest = &cpus[..cpus.len() - SMALL_CPUS];
            let by_core = rest
                .iter()
                .flat_map(|&cpu| std::iter::once(cpu).chain(siblings(cpu)));
            let mut desktop = Vec::new();
            for cpu in by_core {
                if desktop.len() == rest.len() - shared {
                    break;
                }
                if rest.contains(&cpu) && !desktop.contains(&cpu) {
                    desktop.push(cpu);
                }
            }
            rest.iter()
                .copied()
                .filter(|cpu| !desktop.contains(cpu))
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine without SMT, or whose topology cannot be read.
    fn alone(_: usize) -> Vec<usize> {
        Vec::new()
    }

    #[test]
    fn cpus_are_set_aside_only_where_enough_are_left() {
        // The desktop's 1 up to 31 CPUs, 2 from 32, and the small jobs' 2.
        for (cpus, shared) in [
            (0, 0),
            (1, 1),
            (3, 3),
            (8, 8),
            (9, 6),
            (16, 13),
            (31, 28),
            (32, 28),
            (64, 58),
        ] {
            assert_eq!(shared_cpus(cpus), shared, "{cpus} CPUs");
        }
    }

    #[test]
    fn the_highest_cpus_are_picked() {
        assert_eq!(highest(&[0, 1, 2, 3], 2), &[2, 3]);
        assert_eq!(highest(&[0, 4, 9], 2), &[4, 9]);
        assert_eq!(highest(&[5], 2), &[5]);
        assert_eq!(highest(&[], 2), &[] as &[usize]);
    }

    #[test]
    fn the_cpus_of_each_size_are_as_many_as_the_limits_count() {
        for n in (0..=36).chain([64]) {
            let cpus: Vec<usize> = (0..n).collect();
            let small = cpus_of(Size::Small, &cpus, alone);
            assert_eq!(small, highest(&cpus, 2), "{n} CPUs");
            let medium = cpus_of(Size::Medium, &cpus, alone);
            assert_eq!(medium.len(), shared_cpus(n), "{n} CPUs");
            assert_eq!(medium, cpus_of(Size::Large, &cpus, alone), "{n} CPUs");
            if medium.len() < n {
                assert!(!medium.contains(&0), "{n} CPUs: the desktop's");
                assert!(!small.iter().any(|cpu| medium.contains(cpu)), "{n} CPUs");
            }
        }
    }

    #[test]
    fn the_desktop_keeps_whole_cores() {
        let shared = |n: usize, siblings: &dyn Fn(usize) -> Vec<usize>| {
            cpus_of(Size::Large, &(0..n).collect::<Vec<_>>(), siblings)
        };
        // Siblings numbered apart: 0 and 16 are one core of 16.
        let apart = |cpu: usize| vec![cpu % 16, cpu % 16 + 16];
        assert_eq!(
            shared(32, &apart),
            (1..16).chain(17..30).collect::<Vec<_>>()
        );
        // Side by side: 0 and 1.
        let beside = |cpu: usize| vec![cpu & !1, cpu | 1];
        assert_eq!(shared(32, &beside), (2..30).collect::<Vec<_>>());
        // One CPU is all it keeps here, not its sibling too.
        let of_eight = |cpu: usize| vec![cpu % 8, cpu % 8 + 8];
        assert_eq!(shared(16, &of_eight), (1..14).collect::<Vec<_>>());
        // A sibling outside gatr's own CPUs, or among the small jobs', is
        // not the desktop's to keep.
        let last = |_: usize| vec![33, 99];
        assert_eq!(shared(34, &last), (2..32).collect::<Vec<_>>());
    }

    #[test]
    fn a_set_with_gaps_is_divided_by_position() {
        let cpus = [1, 3, 5, 7, 9, 11, 13, 15, 17];
        assert_eq!(cpus_of(Size::Small, &cpus, alone), [15, 17]);
        assert_eq!(cpus_of(Size::Medium, &cpus, alone), [3, 5, 7, 9, 11, 13]);
        assert_eq!(cpus_of(Size::Medium, &cpus[..3], alone), [1, 3, 5]);
    }

    #[test]
    fn parallelism_is_a_share_of_the_shared_cpus_by_weight() {
        for (total, medium, large) in [(1, 28, 28), (2, 14, 28), (3, 9, 18), (4, 7, 14)] {
            assert_eq!(parallelism(Lane::Medium, 32, total), medium, "of {total}");
            assert_eq!(parallelism(Lane::Large, 32, total), large, "of {total}");
        }
        // At least the size's least, where there are as many.
        assert_eq!(parallelism(Lane::Medium, 32, 50), 2);
        assert_eq!(parallelism(Lane::Large, 32, 50), 4);
        assert_eq!(parallelism(Lane::Large, 3, 3), 3);
        assert_eq!(parallelism(Lane::Medium, 1, 4), 1);
        assert_eq!(parallelism(Lane::Medium, 0, 0), 1);
    }
}
