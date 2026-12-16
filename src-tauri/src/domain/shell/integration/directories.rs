use super::*;

impl ShellDirs {
    /// Reads the directories for `shell`, found at `shell_path`, given the
    /// `home` and what the app's environment `exported`. A zsh user
    /// usually sets `ZDOTDIR` in `~/.zshenv`, which an app launched from the
    /// desktop never reads, so zsh itself is asked when it is not exported:
    /// `-fc` reads no user file and gives the directory of `.zshenv`, `-ilc`
    /// reads them all and gives the directory of the others. `nu` is asked
    /// for its last vendor autoload directory, the one nushell keeps for
    /// the user's own tools and loads after `config.nu`. Each shell has
    /// `timeout` to answer.
    pub(super) fn from_env(
        shell: &Shell,
        shell_path: &Path,
        home: PathBuf,
        exported: &Exported,
        timeout: Duration,
    ) -> Self {
        let zdotdir = |flags| {
            (*shell == Shell::Zsh)
                .then(|| {
                    resolve_zdotdir(exported.zdotdir.clone(), || {
                        super::super::login_shell_var(shell_path, flags, "ZDOTDIR", timeout)
                    })
                })
                .flatten()
        };
        Self {
            early_zdotdir: zdotdir("-fc"),
            zdotdir: zdotdir("-ilc"),
            home,
            // A relative value is invalid and is ignored.
            xdg_config_home: exported
                .xdg_config_home
                .clone()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute()),
            nu_autoload: (*shell == Shell::Nu)
                .then(|| {
                    super::super::login::ask_shell(
                        shell_path,
                        "-c",
                        |marker| {
                            format!("print $\"{marker}($nu.vendor-autoload-dirs | last){marker}\"")
                        },
                        timeout,
                    )
                })
                .flatten()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute()),
        }
    }

    /// The startup files that source the env script for a POSIX-family shell.
    ///
    /// - zsh: `.zshenv`, the only file a shell that is neither a login nor an
    ///   interactive shell reads, `zsh -c` or a script run by cron, then
    ///   `.zprofile`, read by login shells after macOS's `path_helper` has
    ///   moved `/etc/paths` ahead of what `.zshenv` put first, and `.zshrc`,
    ///   read by interactive shells, where the block follows the PATH
    ///   changes of that file
    /// - bash: the one login file bash reads, the first existing of
    ///   `.bash_profile`, `.bash_login` and `.profile`, never a new
    ///   `.bash_profile` that would hide an existing `.profile`, plus
    ///   `.bashrc`, the only file of the terminals that are not login shells
    /// - the sh family: `.profile`
    /// - fish and nushell: none, each loads a file of its own from a
    ///   directory; nushell's, a vendor autoload directory, covers neither
    ///   `nu -c`, which reads no file at all, nor `nu -l -c`, which skips
    ///   the autoload directories
    /// - an uncovered shell: none
    pub(super) fn startup_files(&self, shell: &Shell) -> Vec<PathBuf> {
        let home = &self.home;
        match shell {
            Shell::Zsh => {
                let early = self.early_zdotdir.as_ref().unwrap_or(home);
                let dir = self.zdotdir.as_ref().unwrap_or(home);
                vec![
                    early.join(".zshenv"),
                    dir.join(".zprofile"),
                    dir.join(".zshrc"),
                ]
            }
            Shell::Bash => {
                let login = [".bash_profile", ".bash_login", ".profile"]
                    .into_iter()
                    .map(|name| home.join(name))
                    .find(|path| path.exists())
                    .unwrap_or_else(|| home.join(".bash_profile"));
                vec![login, home.join(".bashrc")]
            }
            Shell::Sh => vec![home.join(".profile")],
            Shell::Fish | Shell::Nu | Shell::Uncovered(_) => Vec::new(),
        }
    }

    /// `$XDG_CONFIG_HOME`, else `~/.config`, where fish, PowerShell, xonsh
    /// and elvish read their configuration on every Unix.
    fn config_home(&self) -> PathBuf {
        self.xdg_config_home
            .clone()
            .unwrap_or_else(|| self.home.join(".config"))
    }

    /// The fish snippet, which fish sources from its `conf.d` at startup.
    pub(super) fn fish_conf(&self) -> PathBuf {
        self.config_home()
            .join("fish")
            .join("conf.d")
            .join("fadogen.fish")
    }

    /// Where nushell reads `config.nu`: under `$XDG_CONFIG_HOME`, else under
    /// the platform's configuration directory, which is not `~/.config` on
    /// macOS.
    pub(super) fn nu_config(&self) -> PathBuf {
        let base = match &self.xdg_config_home {
            None if cfg!(target_os = "macos") => self.home.join("Library/Application Support"),
            _ => self.config_home(),
        };
        base.join("nushell").join("config.nu")
    }

    /// The warning for the uncovered shell `name`: its usual startup file,
    /// one that its `-c` mode reads too where there is one, and the line
    /// that puts `shims_dir` first on PATH there. An unknown shell gets no
    /// file, and the directory itself stands for the line.
    pub(super) fn uncovered_warning(&self, name: &str, shims_dir: &Path) -> ShellWarning {
        let home = &self.home;
        let (path, line) = match name {
            // tcsh reads `.cshrc` when `.tcshrc` is missing, so a new
            // `.tcshrc` would hide an existing `.cshrc`.
            "tcsh" | "csh" => {
                let tcshrc = home.join(".tcshrc");
                let file = if name == "tcsh" && (tcshrc.exists() || !home.join(".cshrc").exists()) {
                    tcshrc
                } else {
                    home.join(".cshrc")
                };
                let line = format!("set path = ( {} $path:q )", sh_quote(shims_dir));
                (Some(file), line)
            }
            "pwsh" => (
                Some(self.config_home().join("powershell").join("profile.ps1")),
                format!(
                    "$env:PATH = {} + [IO.Path]::PathSeparator + $env:PATH",
                    doubled_quote(shims_dir)
                ),
            ),
            "xonsh" => (
                Some(self.config_home().join("xonsh").join("rc.xsh")),
                format!("$PATH.insert(0, {})", backslash_quote(shims_dir)),
            ),
            "elvish" => (
                Some(self.config_home().join("elvish").join("rc.elv")),
                format!("set paths = [{} $@paths]", doubled_quote(shims_dir)),
            ),
            _ => (None, shims_dir.display().to_string()),
        };
        ShellWarning {
            path,
            line,
            reason: ShellWarningReason::UncoveredShell {
                shell: name.to_string(),
            },
        }
    }
}

/// A zsh startup directory: the exported `ZDOTDIR`, else the one `ask`
/// reads from zsh. Only an absolute path is valid.
pub(super) fn resolve_zdotdir(
    exported: Option<OsString>,
    ask: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    exported
        .filter(|value| !value.is_empty())
        .or_else(ask)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}
