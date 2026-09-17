//! The key prefixes a Laravel project's cache keys carry (ADR 0025).
//!
//! An instance of Redis or Valkey has no database per project: the prefix
//! its configuration gives the keys is the only thing that tells one
//! project's from another's, so a switch copies under those prefixes and
//! touches nothing else. This module is where Laravel's own configuration
//! is read, and it follows that configuration's versions, not the
//! derivation of the project's services.

use crate::domain::units::catalog::CachePrefixes;

/// The prefixes a Laravel project's keys carry, from the `.env` keys that
/// name them. `named` answers `None` for a key the file does not name at
/// all — which is what lets a default apply — and `Some("")` for one it
/// names null or empty, a prefix Laravel then leaves off the keys.
///
/// `config/database.php` prefixes the whole Redis connection with
/// `REDIS_PREFIX`, whose default is `Str::slug(APP_NAME).'-database-'`
/// since Laravel 12 and `Str::slug(APP_NAME, '_').'_database_'` before it:
/// the keys on disk carry whichever spelling wrote them, so both are this
/// project's. `config/horizon.php` gives Horizon its own connection under
/// `HORIZON_PREFIX`, whose default is `Str::slug(APP_NAME, '_').'_horizon:'`
/// in every Horizon release — a project without Horizon simply has no key
/// there.
///
/// `CACHE_PREFIX` is NOT one of them: the client prefixes every command
/// with the connection's prefix, so a cache key reads
/// `laravel-database-laravel-cache-…` and the connection prefix already
/// covers it — in the logical database that connection selects, which is
/// the one the copy finds it in.
///
/// A connection prefix the `.env` empties — a literal empty value, or the
/// `null` sentinel Laravel reads as one — leaves every key of the project
/// at the root of an instance every project shares, queues included, with
/// nothing to tell them apart: none of them crosses then.
pub fn laravel(named: &impl Fn(&str) -> Option<String>) -> CachePrefixes {
    let app_name = named("APP_NAME").unwrap_or_else(|| "laravel".to_string());
    let mut prefixes = match named("REDIS_PREFIX") {
        Some(prefix) if prefix.is_empty() => return CachePrefixes::Unknown,
        Some(prefix) => vec![prefix],
        None if !spellable(&app_name) => return CachePrefixes::Unknown,
        None => vec![
            format!("{}-database-", slug(&app_name, '-')),
            format!("{}_database_", slug(&app_name, '_')),
        ],
    };
    match named("HORIZON_PREFIX") {
        // Horizon's own keys are then unbounded too, and stay where they
        // are; the connection prefix still bounds everything else. So does
        // a name this app cannot spell, once that prefix is named outright.
        Some(prefix) if prefix.is_empty() => {}
        Some(prefix) => prefixes.push(prefix),
        None if !spellable(&app_name) => {}
        None => prefixes.push(format!("{}_horizon:", slug(&app_name, '_'))),
    }
    CachePrefixes::Known(prefixes)
}

/// Whether this name is one the transliteration below spells the way
/// Laravel's own does. A name outside the two Latin blocks — a Cyrillic or
/// a Han one, which Laravel spells out in ASCII and this table does not —
/// would derive a prefix matching no key at all: the copy would carry
/// nothing while reporting that it copied, and the way into the pod would
/// prune the whole instance it had just replicated. The project is told its
/// prefixes are unknown instead.
fn spellable(name: &str) -> bool {
    ascii(name)
        .chars()
        .all(|c| c.is_ascii() || !c.is_alphabetic())
}

/// Laravel's `Str::slug`, which is what the default prefixes are built
/// from: the value transliterated to ASCII, the other separator folded
/// into this one, `@` spelled out, then everything but letters, numbers,
/// whitespace and the separator dropped from its lowercase form, runs of
/// separator and whitespace collapsed into one, and that trimmed off both
/// ends.
fn slug(value: &str, separator: char) -> String {
    let flip = if separator == '-' { '_' } else { '-' };
    let folded: String = ascii(value)
        .chars()
        .map(|c| if c == flip { separator } else { c })
        .collect();
    let spelled = folded.replace('@', &format!("{separator}at{separator}"));
    let kept: String = spelled
        .to_lowercase()
        .chars()
        .filter(|c| *c == separator || c.is_alphabetic() || c.is_numeric() || c.is_whitespace())
        .collect();
    let mut slug = String::with_capacity(kept.len());
    for c in kept.chars() {
        if c == separator || c.is_whitespace() {
            if !slug.ends_with(separator) {
                slug.push(separator);
            }
        } else {
            slug.push(c);
        }
    }
    slug.trim_matches(separator).to_string()
}

/// The ASCII of a value, as `Str::slug` takes it: the Latin letters of
/// U+00C0 to U+017F spelled out, every other non-ASCII character left for
/// the filter that follows. Laravel transliterates the whole of Unicode
/// there; a name outside these two blocks keeps its letters instead of
/// losing them, and the copy is what tells the developer nothing crossed.
static LATIN_FOLD: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
    /// One entry per code point from U+00C0 to U+017F, in order; `.` is a
    /// code point this table spells out no letter for.
    const LATIN: &str = "\
        A A A A A A AE C E E E E I I I I D N O O O O O . O U U U U Y TH ss \
        a a a a a a ae c e e e e i i i i d n o o o o o . o u u u u y th y \
        A a A a A a C c C c C c C c D d D d E e E e E e E e E e G g G g \
        G g G g H h H h I i I i I i I i I i IJ ij J j K k k L l L l L l L \
        l L l N n N n N n n N n O o O o O o OE oe R r R r R r S s S s S s \
        S s T t T t T t U u U u U u U u U u U u W w Y y Y Z z Z z Z z s";
    LATIN.split_whitespace().collect()
});

fn ascii(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            u32::from(c)
                .checked_sub(0xC0)
                .and_then(|offset| LATIN_FOLD.get(offset as usize))
                .filter(|folded| **folded != ".")
                .map_or_else(|| c.to_string(), |folded| (*folded).to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `.env` as the derivation hands it over: a key it does not name
    /// is absent, one it names null or empty carries the empty string.
    fn named<'a>(env: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            env.iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[test]
    fn a_laravel_project_naming_no_prefix_carries_the_defaults_of_its_app_name() {
        // config/database.php prefixes the whole Redis connection with
        // `Str::slug(APP_NAME).'-database-'`, and config/horizon.php gives
        // Horizon's own connection `Str::slug(APP_NAME, '_').'_horizon:'`.
        // Laravel 12 moved the connection's separator from `_` to `-`, and
        // the keys on disk carry whichever spelling the version that wrote
        // them used: both are this project's.
        assert_eq!(
            laravel(&named(&[("APP_NAME", "Mon Café")])),
            CachePrefixes::Known(vec![
                "mon-cafe-database-".into(),
                "mon_cafe_database_".into(),
                "mon_cafe_horizon:".into(),
            ])
        );
    }

    #[test]
    fn a_laravel_project_naming_its_own_prefixes_carries_those() {
        // A prefix the `.env` spells out replaces the default it overrides,
        // and only that one: the other keys keep deriving from APP_NAME.
        assert_eq!(
            laravel(&named(&[("APP_NAME", "Shop"), ("REDIS_PREFIX", "shop:")])),
            CachePrefixes::Known(vec!["shop:".into(), "shop_horizon:".into()])
        );

        assert_eq!(
            laravel(&named(&[("APP_NAME", "Shop"), ("HORIZON_PREFIX", "jobs:")])),
            CachePrefixes::Known(vec![
                "shop-database-".into(),
                "shop_database_".into(),
                "jobs:".into(),
            ])
        );
    }

    #[test]
    fn a_cache_prefix_of_its_own_stays_under_the_connection_prefix() {
        // The cache store's own prefix is not a key prefix: phpredis
        // prefixes every command with the connection's, so a cache key
        // reads `laravel-database-shop-cache-…` and the connection prefix
        // already covers it.
        assert_eq!(
            laravel(&named(&[
                ("APP_NAME", "Laravel"),
                ("CACHE_PREFIX", "shop-cache-")
            ])),
            CachePrefixes::Known(vec![
                "laravel-database-".into(),
                "laravel_database_".into(),
                "laravel_horizon:".into(),
            ])
        );
    }

    #[test]
    fn a_connection_prefix_emptied_on_purpose_leaves_no_boundary() {
        // Every key of the project then sits at the root of an instance two
        // modes share with every other project: nothing tells them apart,
        // so the switch carries none of them.
        assert_eq!(
            laravel(&named(&[("APP_NAME", "Laravel"), ("REDIS_PREFIX", "")])),
            CachePrefixes::Unknown
        );
    }

    #[test]
    fn the_transliteration_table_spans_both_latin_blocks() {
        // One entry per code point of U+00C0 to U+017F: a table that
        // drifted by one would silently spell every later letter as its
        // neighbour, and the prefixes derived from an accented APP_NAME
        // would match no key at all.
        assert_eq!(LATIN_FOLD.len(), 0x180 - 0xC0);
        assert_eq!(slug("Łódź Ström & Œuf", '_'), "lodz_strom_oeuf");
        assert_eq!(slug("Crème @ Brûlée", '-'), "creme-at-brulee");
    }

    #[test]
    fn a_name_this_app_cannot_spell_leaves_the_prefixes_unknown() {
        // Laravel transliterates the whole of Unicode; this table covers
        // the two Latin blocks. A name outside them would derive a prefix
        // matching no key at all — the copy would carry nothing while
        // reporting that it copied, and the way into the pod would prune
        // the very instance it had just replicated.
        assert_eq!(
            laravel(&named(&[("APP_NAME", "Привет")])),
            CachePrefixes::Unknown
        );
        // A prefix the `.env` names outright owes that name nothing, and
        // the project crosses on it; only Horizon's own keys, if it runs
        // at all, stay where they are.
        assert_eq!(
            laravel(&named(&[("APP_NAME", "Привет"), ("REDIS_PREFIX", "shop:")])),
            CachePrefixes::Known(vec!["shop:".into()])
        );
    }
}
