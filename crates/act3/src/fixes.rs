//! Inventory of intentional rule patches. Each family declares its bit numbers,
//! switch names and documentation together. Callers keep using the constants
//! in devfix, realfix and livefix, including builds without audit switches.

/// The source of a rule determines which audit controls are meaningful.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A change already present in the pinned reference server.
    Upstream,
    /// Client tables, observed game behavior and device timing.
    Client,
    /// Prep-end bond layer rules established from recorded positions.
    PrepLayers,
}

#[derive(Debug, Clone, Copy)]
pub struct Patch {
    pub name: &'static str,
    pub bit: u64,
    pub description: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct Group {
    pub source: Source,
    pub variable: &'static str,
    pub patches: &'static [Patch],
}

/// A description of the available patches. The standard engine compiles its
/// hot-path checks to constants, with a separate opt-out for solo movement.
pub const LEDGER: &[Group] = &[
    crate::devfix::GROUP,
    crate::realfix::GROUP,
    crate::livefix::GROUP,
];

#[cfg(any(test, feature = "audit-switches"))]
impl Group {
    pub(crate) fn parse(&self, value: &str) -> u64 {
        let mut mask = 0;
        for token in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if token == "all" || (self.source == Source::PrepLayers && token == "1") {
                for patch in self.patches {
                    mask |= patch.bit;
                }
                continue;
            }
            // Historical audit files allow -name only in SH_REAL_FIXES.
            let remove = self.source == Source::Client && token.starts_with('-');
            let name = if remove { &token[1..] } else { token };
            let patch = self
                .patches
                .iter()
                .find(|p| p.name == name)
                .unwrap_or_else(|| {
                    let known = self
                        .patches
                        .iter()
                        .map(|p| p.name)
                        .collect::<Vec<_>>()
                        .join(", ");
                    panic!(
                        "{}: unknown fix {token:?} (known: all, {known})",
                        self.variable
                    );
                });
            if remove {
                mask &= !patch.bit;
            } else {
                mask |= patch.bit;
            }
        }
        mask
    }
}

// Keep the declarations at the point of use so rustdoc on each existing
// constant and the human-readable ledger always describe the same behavior.
macro_rules! declare {
    ($word:ty, $source:ident, $variable:literal;
        $($(#[doc = $line:literal])+ $bit:ident = $position:literal => $name:literal;)+
    ) => {
        $(
            $(#[doc = $line])+
            pub const $bit: $word = 1 << $position;
        )+

        #[cfg(not(feature = "audit-switches"))]
        const ALL: $word = 0 $(| $bit)+;

        pub const GROUP: $crate::fixes::Group = $crate::fixes::Group {
            source: $crate::fixes::Source::$source,
            variable: $variable,
            patches: &[$($crate::fixes::Patch {
                name: $name,
                bit: $bit as u64,
                description: concat!($($line,)+),
            },)+],
        };
    };
}

pub(crate) use declare;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_names_and_bits_are_unique_within_a_group() {
        for group in LEDGER {
            let mut names = std::collections::HashSet::new();
            let mut bits = 0;
            for patch in group.patches {
                assert!(names.insert(patch.name), "duplicate patch {}", patch.name);
                assert!(patch.bit.is_power_of_two());
                assert_eq!(bits & patch.bit, 0, "reused bit for {}", patch.name);
                assert!(!patch.description.trim().is_empty());
                assert_eq!(group.parse(patch.name), patch.bit, "{}", patch.name);
                bits |= patch.bit;
            }
            assert_eq!(group.parse("all"), bits);
            assert_eq!(group.parse(""), 0);
        }
    }

    #[test]
    fn timing_patches_can_be_audited_independently() {
        let client = crate::realfix::GROUP;
        assert_eq!(
            client.parse("bossclock, bossstep, -bossstep"),
            crate::realfix::BOSSCLOCK
        );
        assert_eq!(
            client.parse("solomove, -solomove, fixedstep"),
            crate::realfix::FIXEDSTEP
        );
        let layers = crate::livefix::GROUP;
        assert_eq!(layers.parse("1"), layers.parse("all"));
    }
}
