use super::*;

/// The raw value of one key in a dotenv text, through the same parser as
/// the derivation (last occurrence wins, quotes and references resolved).
pub fn lookup(env: &str, key: &str, dialect: Dialect) -> Option<String> {
    parse_env(env, dialect).get(key).cloned()
}

/// Minimal dotenv parsing, matching how phpdotenv reads the same file:
/// `KEY=VALUE` lines, optional `export ` prefix, full-line `#` comments,
/// and the last occurrence of a repeated key winning (the immutable writer
/// only protects the pre-load environment). Values follow phpdotenv's
/// `EntryParser` boundaries and resolve `${name}` references, see
/// [`parse_value`].
pub(super) fn parse_env(env: &str, dialect: Dialect) -> HashMap<String, String> {
    read_env(env, dialect, |_| {}).0
}

/// Process discovery needs to distinguish an empty file from an incomplete
/// edit. Keep the same expansion and precedence as service discovery.
pub(crate) fn checked_env(
    env: &str,
    dialect: Dialect,
    referenced: &mut std::collections::BTreeSet<String>,
) -> Option<HashMap<String, String>> {
    let (values, valid) = read_env(env, dialect, |key| {
        referenced.insert(key.to_owned());
    });
    valid.then_some(values)
}

// Count expanded bytes across all assignments, including overwritten keys.
// A small file with repeated references can otherwise grow exponentially.
const MAX_EXPANDED: usize = 1024 * 1024;

fn read_env(
    env: &str,
    dialect: Dialect,
    mut referenced: impl FnMut(&str),
) -> (HashMap<String, String>, bool) {
    let mut values = HashMap::new();
    let mut expanded = 0;
    let mut valid = !env.contains('\0');
    let mut lines = env.trim_start_matches('\u{feff}').lines();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.trim_prefix("export ");
        let Some((key, value)) = line.split_once('=') else {
            valid = false;
            continue;
        };
        let key = key.trim();
        valid &= !key.is_empty()
            && key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.'));
        if key.is_empty() {
            continue;
        }
        // phpdotenv accepts quoted values spanning physical lines: as long
        // as the opening quote is unterminated, the next line belongs to
        // the value.
        let mut value = value.trim_start().to_string();
        if let Some(quote @ ('\'' | '"')) = value.chars().next() {
            let mut part = &value[1..];
            while !closes_quote(part, quote) {
                let Some(next) = lines.next() else {
                    valid = false;
                    break;
                };
                value.push('\n');
                value.push_str(next);
                part = next;
            }
        }
        valid &= valid_value(&value, dialect);
        let value = parse_value(
            &value,
            &mut |name| {
                referenced(name);
                values.get(name).map(String::as_str)
            },
            dialect,
        );
        expanded += value.len();
        if expanded > MAX_EXPANDED {
            return (HashMap::new(), false);
        }
        values.insert(key.to_string(), value);
    }
    (values, valid)
}

fn valid_value(raw: &str, dialect: Dialect) -> bool {
    let raw = raw.trim();
    let Some(quote @ ('\'' | '"')) = raw.chars().next() else {
        return dialect == Dialect::Symfony
            || !raw
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .contains(char::is_whitespace);
    };
    let mut chars = raw[1..].chars();
    while let Some(c) = chars.next() {
        if c == quote {
            let tail = chars.as_str().trim_start();
            return tail.is_empty() || tail.starts_with('#');
        }
        if quote == '"' && c == '\\' {
            let escaped = chars.next();
            if dialect == Dialect::Laravel
                && !matches!(
                    escaped,
                    Some('"' | '\\' | '$' | 'f' | 'n' | 'r' | 't' | 'v')
                )
            {
                return false;
            }
        }
    }
    false
}

/// Scan each physical line once, even when the file ends inside a quote.
fn closes_quote(line: &str, quote: char) -> bool {
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == quote {
            return true;
        }
        if quote == '"' && c == '\\' {
            chars.next();
        }
    }
    false
}

/// One value as phpdotenv's `EntryParser` state machine reads it. A quoted
/// value ends at its closing quote (a `#` inside belongs to the value, an
/// inline comment after it is dropped); an unquoted value ends at the first
/// `#`, spaced or not; double quotes unescape `\"`, `\\`, `\$` and
/// `\f \n \r \t \v`; single quotes are verbatim. `${name}` references
/// resolve against the keys already defined above (phpdotenv's Resolver,
/// strictly top-down) in unquoted and double-quoted values, never in single
/// quotes. Where phpdotenv rejects the whole file (unterminated quote,
/// unknown escape), a `.env` the app itself could not load, the tail is
/// kept literally instead.
fn parse_value<'a>(
    raw: &str,
    defined: &mut impl FnMut(&str) -> Option<&'a str>,
    dialect: Dialect,
) -> String {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('\'') {
        return match rest.find('\'') {
            Some(end) => rest[..end].to_string(),
            None => rest.to_string(),
        };
    }
    if let Some(rest) = raw.strip_prefix('"') {
        return parse_double_quoted(rest, defined, dialect);
    }
    let unquoted = raw
        .split_once('#')
        .map_or(raw, |(before, _)| before)
        .trim_end();
    let chars: Vec<char> = unquoted.chars().collect();
    let mut out = String::with_capacity(unquoted.len());
    let mut i = 0;
    while i < chars.len() && out.len() <= MAX_EXPANDED {
        if chars[i] == '$' {
            i = push_reference(&chars, i, defined, &mut out, dialect);
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// The double-quoted branch of [`parse_value`]: escapes and references.
fn parse_double_quoted<'a>(
    rest: &str,
    defined: &mut impl FnMut(&str) -> Option<&'a str>,
    dialect: Dialect,
) -> String {
    let chars: Vec<char> = rest.chars().collect();
    let mut out = String::with_capacity(rest.len());
    let mut i = 0;
    while i < chars.len() && out.len() <= MAX_EXPANDED {
        match chars[i] {
            '"' => break,
            '\\' => {
                // An escaped dollar lands here, so it can never start a
                // reference below.
                match chars.get(i + 1) {
                    Some(&escaped @ ('"' | '\\' | '$')) => out.push(escaped),
                    Some('f') => out.push('\u{000C}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('v') => out.push('\u{000B}'),
                    Some(&other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
                i += 2;
            }
            '$' => i = push_reference(&chars, i, defined, &mut out, dialect),
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Starting at the `$` at `chars[at]`, appends the resolved `${name}`
/// reference and returns the next index. An incomplete pattern falls back to
/// a literal `$`, and an undefined name keeps the whole reference literal,
/// both exactly phpdotenv's Resolver.
fn push_reference<'a>(
    chars: &[char],
    at: usize,
    defined: &mut impl FnMut(&str) -> Option<&'a str>,
    out: &mut String,
    dialect: Dialect,
) -> usize {
    if chars.get(at + 1) != Some(&'{') {
        // Unbraced $VAR: symfony/dotenv expands it ([A-Za-z_][A-Za-z0-9_]*,
        // an undefined reference becoming the empty string); phpdotenv
        // leaves it literal.
        if dialect == Dialect::Symfony
            && chars
                .get(at + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == '_')
        {
            let mut end = at + 1;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let name: String = chars[at + 1..end].iter().collect();
            out.push_str(defined(&name).unwrap_or_default());
            return end;
        }
        out.push('$');
        return at + 1;
    }
    let mut end = at + 2;
    while end < chars.len()
        && (chars[end].is_ascii_alphanumeric() || chars[end] == '_' || chars[end] == '.')
    {
        end += 1;
    }
    if end == at + 2 || chars.get(end) != Some(&'}') {
        out.push('$');
        return at + 1;
    }
    let name: String = chars[at + 2..end].iter().collect();
    match (defined(&name), dialect) {
        (Some(value), _) => out.push_str(value),
        // symfony/dotenv resolves an undefined ${VAR} to the empty string;
        // phpdotenv keeps it literal.
        (None, Dialect::Symfony) => {}
        (None, Dialect::Laravel) => {
            out.push_str("${");
            out.push_str(&name);
            out.push('}');
        }
    }
    end + 1
}
