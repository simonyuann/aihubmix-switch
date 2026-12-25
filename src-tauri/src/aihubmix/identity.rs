//! The spelling of a saved platform ID is part of its identity. Never normalize
//! application aliases, account numbers or group numbers when looking up a row.

const PREFIX: &str = "aihubmix-";
const ACCOUNT: &str = "-account-";
const SERVICE: &str = "-service-";

pub(crate) fn provider_id(app: &str, user: i64) -> String {
    format!("{PREFIX}{app}{ACCOUNT}{user}")
}

pub(crate) fn service_id(app: &str, user: i64, group: i64) -> String {
    format!("{}{SERVICE}{group}", provider_id(app, user))
}

/// Raw parts of an ID in the given app's reserved namespace. Even an empty
/// account or a broken service suffix reserves the ID. This grants no access.
#[derive(Clone, Copy)]
pub(crate) struct PlatformId<'a> {
    account: &'a str,
    group: Option<&'a str>,
}

impl<'a> PlatformId<'a> {
    pub(crate) fn split(app: &str, id: &'a str) -> Option<Self> {
        let tail = id
            .strip_prefix(PREFIX)?
            .strip_prefix(app)?
            .strip_prefix(ACCOUNT)?;
        let (account, group) = match tail.split_once(SERVICE) {
            Some((account, group)) => (account, Some(group)),
            None => (tail, None),
        };
        Some(Self { account, group })
    }

    /// DSH preflight must notice other accounts even on malformed group rows.
    pub(crate) fn account_number(self) -> Option<i64> {
        self.account.parse().ok()
    }

    pub(crate) fn positive_account(self) -> Option<i64> {
        self.account_number().filter(|n| *n > 0)
    }

    pub(super) fn group_number(self) -> Option<i64> {
        self.group?.parse().ok()
    }

    pub(super) fn has_group(self) -> bool {
        self.group.is_some()
    }

    fn valid_group_or_legacy(self) -> bool {
        !self.has_group() || self.group_number().is_some_and(|n| n > 0)
    }

    /// Native card recognition accepts numeric spellings such as +7 and 007.
    /// This only identifies a candidate for the separate ownership check.
    pub(super) fn numeric_card_owner(app: &str, id: &'a str) -> Option<i64> {
        Self::split(app, id)
            .filter(|parts| parts.valid_group_or_legacy())
            .and_then(Self::positive_account)
    }

    fn exact_account(self, user: i64) -> bool {
        self.account == user.to_string()
    }

    /// Policy and managed DSH rows require the exact account spelling. Policy
    /// additionally requires a positive signed-in or recovery account.
    pub(crate) fn matches_account(self, user: i64) -> bool {
        self.exact_account(user) && self.valid_group_or_legacy()
    }

    /// Group bindings use the exact account prefix even if the suffix is
    /// malformed. Only operations that need a number should parse the group.
    pub(super) fn group_for(app: &str, user: i64, id: &'a str) -> Option<Self> {
        Self::split(app, id).filter(|parts| parts.has_group() && parts.exact_account(user))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_identity_round_trips_each_app_and_preserves_raw_app_spelling() {
        for app in crate::AppType::all() {
            let name = app.as_str();
            let legacy = provider_id(name, 12);
            let grouped = service_id(name, 12, 34);
            assert_eq!(legacy, format!("aihubmix-{name}-account-12"));
            assert_eq!(grouped, format!("{legacy}-service-34"));
            let parts = PlatformId::split(name, &legacy).unwrap();
            assert!(parts.matches_account(12));
            assert!(!parts.has_group());
            assert!(PlatformId::group_for(name, 12, &legacy).is_none());
            let parts = PlatformId::group_for(name, 12, &grouped).unwrap();
            assert_eq!(parts.group_number(), Some(34));
            assert!(parts.matches_account(12));
        }
        let raw = service_id("claude_desktop", 1, 2);
        assert_eq!(raw, "aihubmix-claude_desktop-account-1-service-2");
        assert!(PlatformId::split("claude-desktop", &raw).is_none());
        assert!(PlatformId::split("claude", &raw).is_none());
    }

    #[test]
    fn platform_identity_dsh_targets_require_positive_accounts_even_on_broken_groups() {
        for (suffix, expected) in [
            ("+02-service-bad", Some(2)),
            ("2-service-", Some(2)),
            ("-2-service-1", None),
            ("0", None),
            ("9223372036854775808", None),
        ] {
            let id = format!("aihubmix-dsh-account-{suffix}");
            let parts = PlatformId::split("dsh", &id).unwrap();
            assert_eq!(parts.positive_account(), expected, "{suffix}");
            assert_eq!(PlatformId::numeric_card_owner("dsh", &id), None);
        }
    }
}
