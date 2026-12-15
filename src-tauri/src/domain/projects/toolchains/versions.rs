use semver::{Comparator, Prerelease, Version};

pub fn required_update<'a>(minimum: &'a str, rustc: &str) -> Option<&'a str> {
    let floor = Comparator::parse(&format!(">={minimum}")).ok()?;
    let mut active =
        Version::parse(rustc.strip_prefix("rustc ")?.split_whitespace().next()?).ok()?;
    active.pre = Prerelease::EMPTY;
    (!floor.matches(&active)).then_some(minimum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_releases_numerically_including_optional_patch() {
        let active = "rustc 1.100.1 (20ddd0171 2026-11-25)";
        assert_eq!(required_update("1.99", active), None);
        assert_eq!(required_update("1.100.1", active), None);
        assert_eq!(required_update("1.100.2", active), Some("1.100.2"));
        assert_eq!(required_update("1.101", active), Some("1.101"));
    }

    #[test]
    fn cargo_ignores_pre_release_identifiers_for_the_rust_floor() {
        assert_eq!(
            required_update("1.101", "rustc 1.101.0-nightly (abc 2026-11-25)"),
            None
        );
    }
}
