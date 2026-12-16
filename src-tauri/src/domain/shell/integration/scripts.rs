use super::*;

/// Quotes `value` as one POSIX shell word.
pub(super) fn sh_quote(value: &Path) -> String {
    format!("'{}'", value.display().to_string().replace('\'', r"'\''"))
}

/// Quotes `value` as one fish word or one Python string literal, both of
/// which escape a quote and a backslash with a backslash.
pub(super) fn backslash_quote(value: &Path) -> String {
    let escaped = value
        .display()
        .to_string()
        .replace('\\', r"\\")
        .replace('\'', r"\'");
    format!("'{escaped}'")
}

/// Quotes `value` as one nushell string. A single-quoted one has no escape,
/// so a value holding a quote takes a raw string, with enough `#` to close
/// it after the value only.
pub(super) fn nu_quote(value: &Path) -> String {
    let value = value.display().to_string();
    if !value.contains('\'') {
        return format!("'{value}'");
    }
    let mut hashes = "#".to_string();
    while value.contains(&format!("'{hashes}")) {
        hashes.push('#');
    }
    format!("r{hashes}'{value}'{hashes}")
}

/// Quotes `value` as one PowerShell or elvish string, both of which double
/// a quote and read a backslash as itself.
pub(super) fn doubled_quote(value: &Path) -> String {
    format!("'{}'", value.display().to_string().replace('\'', "''"))
}

/// A POSIX script that puts `shims_dir` first on PATH. A PATH that already
/// starts with it is left alone, so nested shells do not stack copies; a
/// PATH holding it further down, as `path_helper` leaves it in a nested
/// login shell, gets it back in front.
pub(super) fn posix_env_script(shims_dir: &Path) -> String {
    let dir = sh_quote(shims_dir);
    format!(
        "{GENERATED_HEADER}\n\
         case \"${{PATH}}\" in\n    \
             {dir}|{dir}:*) ;;\n    \
             *) export PATH={dir}\"${{PATH:+:${{PATH}}}}\" ;;\n\
         esac\n"
    )
}

/// The fish line: `fish_add_path` moves the directory to the front without
/// duplicating it, for this session only.
pub(super) fn fish_line(shims_dir: &Path) -> String {
    format!(
        "fish_add_path --global --move --path {}",
        backslash_quote(shims_dir)
    )
}

/// The nushell line that puts `shims_dir` first on PATH: `path add` moves it
/// to the front without duplicating it, and comes from the standard library,
/// which nushell does not load by itself.
pub(super) fn nu_line(shims_dir: &Path) -> String {
    format!(
        "use std/util \"path add\"; path add {}",
        nu_quote(shims_dir)
    )
}

/// The startup file line that sources `env_script`. It stays silent and
/// succeeds once the app data is gone, by `make reset` or by hand, rather
/// than failing every new shell.
pub(super) fn source_line(env_script: &Path) -> String {
    let script = sh_quote(env_script);
    format!("if [ -r {script} ]; then . {script}; fi")
}
