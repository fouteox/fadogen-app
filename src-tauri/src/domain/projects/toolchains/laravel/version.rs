pub fn cli_version(output: &str) -> Option<&str> {
    output
        .strip_prefix("Laravel CLI ")?
        .split_whitespace()
        .next()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_the_standalone_cli_from_other_laravel_installers() {
        assert_eq!(cli_version("Laravel CLI 0.5.5\r\n"), Some("0.5.5"));
        assert_eq!(cli_version("Laravel Installer 5.26.0"), None);
        assert_eq!(cli_version("Herd Laravel CLI 0.5.5"), None);
        assert_eq!(cli_version("Laravel CLI"), None);
    }
}
