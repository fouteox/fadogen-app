use semver::{Comparator, Prerelease, Version};

/// The release `rustc --version` names, without its pre-release identifier.
pub fn release(rustc: &str) -> Option<Version> {
    let mut active =
        Version::parse(rustc.strip_prefix("rustc ")?.split_whitespace().next()?).ok()?;
    active.pre = Prerelease::EMPTY;
    Some(active)
}

fn floor(minimum: &str) -> Option<Comparator> {
    Comparator::parse(&format!(">={minimum}")).ok()
}

pub fn required_update<'a>(minimum: &'a str, rustc: &str) -> Option<&'a str> {
    let (floor, active) = (floor(minimum)?, release(rustc)?);
    (!floor.matches(&active)).then_some(minimum)
}

/// Whether the compiler is known to be `minimum` or later. A version that
/// cannot be read satisfies nothing.
pub fn satisfies(minimum: &str, rustc: &str) -> bool {
    floor(minimum)
        .zip(release(rustc))
        .is_some_and(|(floor, active)| floor.matches(&active))
}

/// The first release that builds an edition, none for an unknown one.
pub fn edition_floor(edition: &str) -> Option<&'static str> {
    match edition {
        "2015" => Some("1.0"),
        "2018" => Some("1.31"),
        "2021" => Some("1.56"),
        "2024" => Some("1.85"),
        _ => None,
    }
}

pub fn is_rolling(active: &str) -> bool {
    let Some(name) = active.split_whitespace().next() else {
        return false;
    };
    let mut parts = name.split('-');
    matches!(parts.next(), Some("stable" | "beta" | "nightly"))
        && !parts.next().is_some_and(|part| part.parse::<u16>().is_ok())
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

#[test]
fn only_rolling_channels_can_be_updated() {
    assert!(is_rolling("stable-x86_64-unknown-linux-gnu (default)"));
    assert!(is_rolling(
        "nightly-aarch64-apple-darwin (directory override)"
    ));
    assert!(!is_rolling("1.95.0-x86_64-unknown-linux-gnu (default)"));
    assert!(!is_rolling(
        "nightly-2026-01-01-x86_64-unknown-linux-gnu (override)"
    ));
}
