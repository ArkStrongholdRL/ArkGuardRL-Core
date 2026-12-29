//! Reconcile device confirmations with a single speculative batch.
use super::*;
impl<'d> Session<'d> {
    // Replay engine inputs only on demand. A frame may have supplied a
    // missing draw between inputs. Never invent it to make replay succeed.
    pub(super) fn replay(&self, sh: &'d Shared, count: usize) -> View {
        let _view = ViewGuard::new();
        let anchor = self.anchor.as_ref().expect("pending batch");
        let mut view = anchor.before.clone();
        let mut game = anchor.game.clone();
        for input in self.pending.iter().take(count) {
            if let Ok((result, next)) = Self::advance(sh, &view, &mut game, &input.action) {
                if result["patch"].as_object().is_some_and(|m| !m.is_empty()) {
                    view = next;
                    continue;
                }
            }
            for key in AREAS.into_iter().chain([
                "funds",
                "stats",
                "slots",
                "level",
                "frozen",
                "freeRefreshes",
                "upgradePrice",
                "rewardOffer",
                "rewardQueue",
                "command",
                "tacticUpgrades",
                "bonds",
            ]) {
                view.invalidate(key, "missing intermediate observation");
            }
            break;
        }
        view
    }

    pub(super) fn divergence(
        &self,
        sh: &'d Shared,
        confirmed: usize,
        delta: &Value,
        reads: &[slots::Read],
        layout: bool,
    ) -> Option<(usize, Value)> {
        if confirmed == self.pending.len() {
            return None;
        }
        let mut differences = vec![];
        let keys = [
            "funds",
            "level",
            "frozen",
            "freeRefreshes",
            "upgradePrice",
            "slots",
            "hand",
            "temp",
            "board",
            "rewardOffer",
        ];
        let fields = keys.into_iter().filter_map(|key| {
            if layout && AREAS.contains(&key) {
                return None;
            }
            let field = path(key);
            let actual = delta.pointer(&field)?;
            Some((key, field, actual))
        });
        let sparse = reads
            .iter()
            .map(|read| ("cell", read.path.clone(), &read.value, Some(read)));
        for (key, field, actual, read) in fields.map(|(k, p, v)| (k, p, v, None)).chain(sparse) {
            if self.current.needs.contains_key(&field) {
                continue;
            }
            let Some(expected) = self.current.observed_field(&field, read) else {
                continue;
            };
            if actual.is_null() && !matches!(key, "rewardOffer" | "cell") {
                continue;
            }
            if self.current.matches_observation(key, expected, actual) {
                continue;
            }

            differences.push((key, field, actual, read, expected));
        }
        if differences.is_empty() {
            return None;
        }
        let _view = ViewGuard::new();
        let anchor = self.anchor.as_ref()?;
        let mut view = anchor.before.clone();
        let mut game = anchor.game.clone();
        // Search all conflicting observations together in one forward pass.
        // If the frame fits no prefix, trust only explicit confirmations.
        let mut index = confirmed;
        for (i, input) in self.pending.iter().enumerate() {
            if i == confirmed {
                differences.retain(|(_, field, _, read, expected)| {
                    view.observed_field(field, *read) != Some(*expected)
                });
                if differences.is_empty() {
                    return None;
                }
            }
            if i >= confirmed
                && differences.iter().all(|(key, field, actual, read, _)| {
                    view.observed_field(field, *read)
                        .is_some_and(|x| view.matches_observation(key, x, actual))
                })
            {
                index = i;
                break;
            }
            if i + 1 == self.pending.len() {
                break;
            }
            let Ok((result, next)) = Self::advance(sh, &view, &mut game, &input.action) else {
                break;
            };
            if result["patch"].as_object().is_none_or(|m| m.is_empty()) {
                break;
            }
            view = next;
        }
        let (_, field, actual, _, expected) = differences.first()?;
        let input = &self.pending[index];
        Some((
            index,
            json!({"seq":input.seq,"action":input.action,"field":field,"expected":expected,"actual":actual}),
        ))
    }
}
