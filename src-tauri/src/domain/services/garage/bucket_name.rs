//! The naming rules a bucket the developer names must follow.
//!
//! The rules are the union of two sources. The S3 general purpose bucket
//! naming rules of AWS:
//! <https://docs.aws.amazon.com/AmazonS3/latest/userguide/bucketnamingrules.html>.
//! And `is_valid_bucket_name` of Garage, in `src/model/bucket_alias_table.rs`,
//! which also refuses `xn--` at the start of any dot-separated label. Every
//! rule beyond Garage's own keeps a name valid on a real S3 as well. The AWS
//! rules that only hold for its account regional namespace and its Transfer
//! Acceleration have no meaning here and are left out.

/// The first naming rule a bucket name breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BucketNameRule {
    /// Between 3 and 63 characters.
    Length,
    /// Only lowercase letters, digits, periods and hyphens.
    Characters,
    /// Begins and ends with a letter or a digit.
    Edges,
    /// No two adjacent periods.
    AdjacentPeriods,
    /// Not formatted as an IP address.
    IpAddress,
    /// No label starting with `xn--`, which marks punycode.
    Punycode,
    /// Not starting with `sthree-` nor `amzn-s3-demo-`.
    ReservedPrefix,
    /// Not ending with a suffix S3 reserves for its access points and its
    /// other kinds of bucket.
    ReservedSuffix,
}

const RESERVED_PREFIXES: [&str; 2] = ["sthree-", "amzn-s3-demo-"];
const RESERVED_SUFFIXES: [&str; 5] = ["-s3alias", "--ol-s3", ".mrap", "--x-s3", "--table-s3"];

/// Checks `name` against the bucket naming rules, returning the first one it
/// breaks.
pub fn validate_bucket_name(name: &str) -> Result<(), BucketNameRule> {
    if !(3..=63).contains(&name.len()) {
        return Err(BucketNameRule::Length);
    }
    if !name
        .chars()
        .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '.' | '-'))
    {
        return Err(BucketNameRule::Characters);
    }
    if name.starts_with(['-', '.']) || name.ends_with(['-', '.']) {
        return Err(BucketNameRule::Edges);
    }
    if name.contains("..") {
        return Err(BucketNameRule::AdjacentPeriods);
    }
    if name.parse::<std::net::IpAddr>().is_ok() {
        return Err(BucketNameRule::IpAddress);
    }
    if name.split('.').any(|label| label.starts_with("xn--")) {
        return Err(BucketNameRule::Punycode);
    }
    if RESERVED_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return Err(BucketNameRule::ReservedPrefix);
    }
    if RESERVED_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        return Err(BucketNameRule::ReservedSuffix);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_within_every_rule_are_accepted() {
        for name in [
            "abc",
            "myapp",
            "my-app-2",
            "a.b-c",
            "123",
            "logs.example.com",
            &"a".repeat(63),
        ] {
            assert_eq!(validate_bucket_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn each_broken_rule_is_named() {
        let cases = [
            ("ab", BucketNameRule::Length),
            ("", BucketNameRule::Length),
            (&*"a".repeat(64), BucketNameRule::Length),
            ("MyApp", BucketNameRule::Characters),
            ("my_app", BucketNameRule::Characters),
            ("my app", BucketNameRule::Characters),
            ("café", BucketNameRule::Characters),
            ("-myapp", BucketNameRule::Edges),
            ("myapp-", BucketNameRule::Edges),
            (".myapp", BucketNameRule::Edges),
            ("myapp.", BucketNameRule::Edges),
            ("my..app", BucketNameRule::AdjacentPeriods),
            ("192.168.5.4", BucketNameRule::IpAddress),
            ("xn--myapp", BucketNameRule::Punycode),
            ("my.xn--app", BucketNameRule::Punycode),
            ("sthree-myapp", BucketNameRule::ReservedPrefix),
            ("amzn-s3-demo-myapp", BucketNameRule::ReservedPrefix),
            ("myapp-s3alias", BucketNameRule::ReservedSuffix),
            ("myapp--ol-s3", BucketNameRule::ReservedSuffix),
            ("myapp.mrap", BucketNameRule::ReservedSuffix),
            ("myapp--x-s3", BucketNameRule::ReservedSuffix),
            ("myapp--table-s3", BucketNameRule::ReservedSuffix),
        ];
        for (name, rule) in cases {
            assert_eq!(validate_bucket_name(name), Err(rule), "{name}");
        }
    }

    #[test]
    fn a_hyphen_inside_a_label_is_not_punycode() {
        assert_eq!(validate_bucket_name("my-xn--app"), Ok(()));
    }
}
