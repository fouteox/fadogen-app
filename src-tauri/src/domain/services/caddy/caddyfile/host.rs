use super::*;

/// The longest a project slug may be: a DNS label, and within the identifier
/// limits of PostgreSQL and MySQL the database name inherits.
const MAX_SLUG_LEN: usize = 63;

/// Cuts an ASCII slug to `max` characters without leaving a trailing hyphen.
fn cut_slug(slug: &str, max: usize) -> &str {
    slug[..slug.len().min(max)].trim_end_matches('-')
}

/// Sanitizes a project name into a valid hostname of at most
/// [`MAX_SLUG_LEN`] characters.
pub fn sanitize_hostname(name: &str) -> String {
    let hostname: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c == ' ' || c == '_' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();

    let hostname = cut_slug(hostname.trim_start_matches('-'), MAX_SLUG_LEN);

    if hostname.is_empty() {
        return "project".to_string();
    }

    if RESERVED_HOSTNAMES.contains(&hostname) {
        format!("{}-project", hostname)
    } else {
        hostname.to_string()
    }
}

/// The `n`th candidate for a sanitized `base`: the base itself for 1, else
/// the base shortened so that it and its `-n` fit in [`MAX_SLUG_LEN`].
pub fn hostname_candidate(base: &str, n: u32) -> String {
    if n == 1 {
        return base.to_string();
    }
    let suffix = format!("-{n}");
    format!("{}{suffix}", cut_slug(base, MAX_SLUG_LEN - suffix.len()))
}

/// Hostname slug a project's Caddyfile serves and is named after: the host
/// label of its local URL, the deduplicated authority every other surface
/// (pods, UI) uses. A URL of an unexpected shape falls back to the sanitized
/// project name, the historical derivation.
pub(crate) fn project_hostname_slug(project: &Project) -> String {
    crate::domain::services::mode::projects::slug_from_local_url(project)
        .unwrap_or_else(|_| sanitize_hostname(&project.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_long_name_is_cut_to_a_dns_label() {
        // The slug is the local domain's label, the database name and the
        // bucket name: 63 characters is the DNS label bound, and PostgreSQL
        // would silently truncate a longer identifier there.
        assert_eq!(sanitize_hostname(&"a".repeat(100)), "a".repeat(63));
    }

    #[test]
    fn a_cut_never_leaves_a_trailing_hyphen() {
        let name = format!("{}-bcd", "a".repeat(62));
        assert_eq!(sanitize_hostname(&name), "a".repeat(62));
    }

    #[test]
    fn a_long_name_cut_down_to_a_reserved_host_still_gets_the_suffix() {
        let name = format!("mailpit{}tail", " ".repeat(56));
        assert_eq!(sanitize_hostname(&name), "mailpit-project");
    }
}
