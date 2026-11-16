//! Text a POSIX shell reads: one quoted word, or a whole script.
//!
//! [`shell_quote`] makes one word of any value, for a command line a shell
//! re-splits: the argv `PodmanPort::ssh` joins.
//!
//! [`Script`] is for a script a shell reads whole, on its standard input or
//! after `sh -c`, and for every command sent to a server over SSH, which
//! `SshClient` only accepts as a script. Its code is constant text written in the source, and every
//! value travels apart from it, the way a prepared statement keeps its
//! parameters out of its SQL: each value is a shell variable, assigned once
//! at the head of the script and only ever read as `"$NAME"`. A variable
//! expands when the shell runs the line that reads it, at any depth, inside
//! a function, a `trap` action or a loop, and stays one value there. No
//! value is ever written into a line the shell reads as code, so none can
//! be read as code, however it is quoted and however many times the shell
//! reads the text that names it.
//!
//! A list whose length the code does not know, files to write or key
//! prefixes, travels the same way as the script's positional parameters,
//! through [`Script::arg`], and the body walks it as `"$@"`.
//!
//! The contract is held by the types: the body only takes `&'static str`,
//! so a `format!` does not compile where code is expected, and a value only
//! enters through [`Script::var`] or [`Script::arg`].

use thiserror::Error;

/// Wraps `value` in single quotes, so a shell reads it back as one word,
/// whatever it carries. An embedded single quote is written `'\''`: close
/// the quote, an escaped quote, open the quote again.
///
/// This is for a word on a command line a shell re-splits. A script a shell
/// reads whole takes its values through [`Script::var`] instead: a quoted
/// word written into a script is read again by every `trap`, `eval` or
/// nested `sh -c` that carries it, one more level each time.
pub(crate) fn shell_quote(value: &str) -> String {
    String::from_utf8(quote_bytes(value.as_bytes())).expect("quoting keeps UTF-8 intact")
}

fn quote_bytes(value: &[u8]) -> Vec<u8> {
    let mut quoted = Vec::with_capacity(value.len() + 2);
    quoted.push(b'\'');
    for &byte in value {
        if byte == b'\'' {
            quoted.extend_from_slice(b"'\\''");
        } else {
            quoted.push(byte);
        }
    }
    quoted.push(b'\'');
    quoted
}

/// Variables a script may not assign: the shell reads them itself, and a
/// value given to one would change how the rest of the script is read or
/// which programs it runs.
const RESERVED: [&str; 14] = [
    "CDPATH", "ENV", "HOME", "IFS", "LANG", "LC_ALL", "OPTARG", "OPTIND", "PATH", "PPID", "PS1",
    "PS2", "PS4", "PWD",
];

/// A value no shell variable can hold.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("the value of {name} carries a NUL byte, which no shell variable can hold")]
pub struct NulInValue {
    /// The variable the value was meant for, `@` for a positional
    /// parameter.
    pub name: &'static str,
}

/// A shell script whose code is constant and whose values travel apart.
///
/// [`Self::render`] writes every variable first, `NAME='…'`, then the
/// positional parameters, `set -- '…' '…'`, then the body.
/// Data variables are spelled in capitals; the body keeps lower case for its
/// own working variables, `i`, `db`, `key`, so the two never meet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script {
    vars: Vec<(&'static str, Vec<u8>)>,
    args: Vec<Vec<u8>>,
    body: Vec<&'static str>,
}

impl Script {
    pub fn new() -> Self {
        Self::default()
    }

    /// A script of `code` alone, which reads no value.
    pub fn from_code(code: &'static str) -> Self {
        let mut script = Self::new();
        script.line(code);
        script
    }

    /// Declares the variable `name`, holding `value`, which the body reads
    /// as `"$NAME"`. Numbers, ports and counters pass here too: one rule,
    /// with no exception to defend.
    ///
    /// `name` must match `[A-Z_][A-Z0-9_]*` and be none of the variables the
    /// shell reads itself, and one name holds one value per script: each is
    /// a mistake in the code, so it panics. A value holding a NUL byte is
    /// refused, since no shell can carry it and truncating it silently
    /// would hand the script another value.
    pub fn var(
        &mut self,
        name: &'static str,
        value: impl AsRef<[u8]>,
    ) -> Result<&mut Self, NulInValue> {
        let value = value.as_ref();
        if value.contains(&0) {
            return Err(NulInValue { name });
        }
        self.declare(name, value.to_vec());
        Ok(self)
    }

    /// Appends `value` to the script's positional parameters, which the
    /// body reads as `"$1"`, `"$2"` or `"$@"` at its top level and hands a
    /// function as its arguments. Refused like [`Self::var`] when it holds
    /// a NUL byte.
    pub fn arg(&mut self, value: impl AsRef<[u8]>) -> Result<&mut Self, NulInValue> {
        let value = value.as_ref();
        if value.contains(&0) {
            return Err(NulInValue { name: "@" });
        }
        self.args.push(value.to_vec());
        Ok(self)
    }

    /// Appends one fragment of code, then a line break. A fragment may span
    /// several lines.
    pub fn line(&mut self, code: &'static str) -> &mut Self {
        self.body.push(code);
        self
    }

    /// Appends another script: its variables join these, its positional
    /// parameters follow these, and its body follows this one.
    pub fn append(&mut self, other: Script) -> &mut Self {
        for (name, value) in other.vars {
            self.declare(name, value);
        }
        self.args.extend(other.args);
        self.body.extend(other.body);
        self
    }

    /// The script as a shell reads it: the assignments, the positional
    /// parameters, then the body.
    pub fn render(&self) -> Vec<u8> {
        let mut text = Vec::new();
        for (name, value) in &self.vars {
            text.extend_from_slice(name.as_bytes());
            text.push(b'=');
            text.extend_from_slice(&quote_bytes(value));
            text.push(b'\n');
        }
        if !self.args.is_empty() {
            text.extend_from_slice(b"set --");
            for value in &self.args {
                text.push(b' ');
                text.extend_from_slice(&quote_bytes(value));
            }
            text.push(b'\n');
        }
        for code in &self.body {
            text.extend_from_slice(code.as_bytes());
            text.push(b'\n');
        }
        text
    }

    fn declare(&mut self, name: &'static str, value: Vec<u8>) {
        assert!(
            is_variable_name(name),
            "`{name}` is not a script variable name"
        );
        assert!(
            !RESERVED.contains(&name),
            "`{name}` is read by the shell itself"
        );
        match self.vars.iter().find(|(declared, _)| *declared == name) {
            Some((_, held)) => {
                assert!(*held == value, "`{name}` is declared twice with two values")
            }
            None => self.vars.push((name, value)),
        }
    }
}

fn is_variable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_wraps_plain_values() {
        assert_eq!(shell_quote("/opt/fadogen"), "'/opt/fadogen'");
    }

    #[test]
    fn shell_quote_escapes_embedded_single_quotes() {
        // value: it's  ->  'it'\''s'
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn shell_quote_neutralizes_injection_attempt() {
        // Every metacharacter ends up inside a single-quoted literal, so the
        // shell treats the whole thing as one inert argument. Each `'` is
        // emitted as `'\''` (close-quote, escaped quote, reopen-quote).
        assert_eq!(
            shell_quote("x'; rm -rf /; echo '"),
            "'x'\\''; rm -rf /; echo '\\'''"
        );
    }

    #[test]
    fn variables_come_first_and_the_body_follows_as_written() {
        let mut script = Script::new();
        script
            .var("NAME", "it's")
            .unwrap()
            .var("PORT", "5432")
            .unwrap();
        script.line("set -eu").line("printf '%s\\n' \"$NAME\"");
        assert_eq!(
            String::from_utf8(script.render()).unwrap(),
            "NAME='it'\\''s'\nPORT='5432'\nset -eu\nprintf '%s\\n' \"$NAME\"\n"
        );
    }

    #[test]
    fn an_appended_script_brings_its_variables_and_its_body() {
        let mut head = Script::new();
        head.var("A", "1").unwrap();
        head.line("first");
        let mut tail = Script::new();
        tail.var("B", "2").unwrap().var("A", "1").unwrap();
        tail.line("second");
        head.append(tail);
        assert_eq!(
            String::from_utf8(head.render()).unwrap(),
            "A='1'\nB='2'\nfirst\nsecond\n"
        );
    }

    #[test]
    fn a_value_carrying_nul_is_refused() {
        assert_eq!(
            Script::new().var("VALUE", "a\0b").unwrap_err(),
            NulInValue { name: "VALUE" }
        );
        assert_eq!(
            Script::new().arg("a\0b").unwrap_err(),
            NulInValue { name: "@" }
        );
    }

    #[test]
    fn positional_parameters_follow_the_variables() {
        let mut script = Script::new();
        script.var("A", "1").unwrap();
        script.arg("x y").unwrap().arg("it's").unwrap();
        script.line("body");
        assert_eq!(
            String::from_utf8(script.render()).unwrap(),
            "A='1'\nset -- 'x y' 'it'\\''s'\nbody\n"
        );
    }

    #[test]
    #[should_panic(expected = "is not a script variable name")]
    fn a_lower_case_name_is_a_mistake() {
        let _ = Script::new().var("value", "x");
    }

    #[test]
    #[should_panic(expected = "is not a script variable name")]
    fn a_name_cannot_carry_code() {
        let _ = Script::new().var("A=1; B", "x");
    }

    #[test]
    #[should_panic(expected = "read by the shell itself")]
    fn a_name_the_shell_reads_is_a_mistake() {
        let _ = Script::new().var("IFS", "x");
    }

    #[test]
    #[should_panic(expected = "declared twice with two values")]
    fn one_name_holds_one_value() {
        let mut head = Script::new();
        head.var("A", "1").unwrap();
        let mut tail = Script::new();
        tail.var("A", "2").unwrap();
        head.append(tail);
    }

    /// Values a shell would read as code anywhere but inside a variable.
    #[cfg(unix)]
    const HOSTILE: &[&str] = &[
        "'",
        "\"",
        "$HOME",
        "`id`",
        "\\",
        "\\\\n",
        "line\nbreak",
        "\n",
        "'\\''",
        "$(id)",
        "; rm -rf /",
        "",
        " leading and trailing ",
        "*",
        "-n",
        "%s %d",
        "été 東京 🦀",
        "it's \"$(touch WITNESS)\" `touch WITNESS` ${HOME} \\'",
    ];

    /// Runs `script` under `/bin/sh` from `cwd`, standard output whole.
    #[cfg(unix)]
    fn run(script: &Script, cwd: &std::path::Path) -> std::process::Output {
        use std::io::Write;
        let mut child = std::process::Command::new("/bin/sh")
            .arg("-s")
            .current_dir(cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&script.render())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn hostile_values_reach_the_body_intact_wherever_it_reads_them() {
        // Each value is read four ways: at the top level, in a function, in
        // the action of a `trap` the shell reads again when it fires, and in
        // a function that trap calls. Every reading must print exactly the
        // bytes the value was given, and nothing may run.
        for value in HOSTILE {
            let cwd = tempfile::tempdir().unwrap();
            let mut script = Script::new();
            script.var("VALUE", value).unwrap();
            script.line("set -eu");
            script.line("show() { printf '[%s]' \"$VALUE\"; }");
            script.line("trap 'printf \"[%s]\" \"$VALUE\"; show' EXIT");
            script.line("printf '[%s]' \"$VALUE\"");
            script.line("show");
            let output = run(&script, cwd.path());
            assert!(
                output.status.success(),
                "{value:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let once = format!("[{value}]");
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                once.repeat(4),
                "{value:?}"
            );
            assert!(
                !cwd.path().join("WITNESS").exists(),
                "{value:?} ran a command"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn hostile_positional_parameters_reach_the_body_intact() {
        // The whole list at once, read at the top level and by a function
        // it is handed to: each value stays one parameter, whatever it
        // holds, the empty one included.
        let cwd = tempfile::tempdir().unwrap();
        let mut script = Script::new();
        for value in HOSTILE {
            script.arg(value).unwrap();
        }
        script.line("set -eu");
        script.line("each() { for value do printf '[%s]' \"$value\"; done; }");
        script.line("trap 'each \"$@\"' EXIT");
        script.line("each \"$@\"");
        let output = run(&script, cwd.path());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let once: String = HOSTILE.iter().map(|value| format!("[{value}]")).collect();
        assert_eq!(String::from_utf8(output.stdout).unwrap(), once.repeat(2));
        assert!(!cwd.path().join("WITNESS").exists());
    }

    #[cfg(unix)]
    #[test]
    fn hostile_values_survive_a_nested_shell_that_reads_them_from_its_environment() {
        // A value handed to a child shell goes through its environment,
        // never through the text of its command: the child reads it as
        // `"$VALUE"` exactly as this script does.
        for value in HOSTILE {
            let cwd = tempfile::tempdir().unwrap();
            let mut script = Script::new();
            script.var("VALUE", value).unwrap();
            script.line("VALUE=$VALUE sh -c 'printf \"[%s]\" \"$VALUE\"'");
            let output = run(&script, cwd.path());
            assert!(output.status.success(), "{value:?}");
            assert_eq!(
                String::from_utf8(output.stdout).unwrap(),
                format!("[{value}]"),
                "{value:?}"
            );
            assert!(
                !cwd.path().join("WITNESS").exists(),
                "{value:?} ran a command"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_utf8_reaches_the_body_intact() {
        let cwd = tempfile::tempdir().unwrap();
        let value: &[u8] = b"caf\xe9 '\xff";
        let mut script = Script::new();
        script.var("VALUE", value).unwrap();
        script.line("printf '%s' \"$VALUE\"");
        assert_eq!(run(&script, cwd.path()).stdout, value);
    }
}
