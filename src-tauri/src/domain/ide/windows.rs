use super::{installations, model::Ide, path_directories};
use crate::infra::command::silent_cmd;
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
};

fn executable(ide: Ide) -> &'static str {
    match ide {
        Ide::Vscode => "Code.exe",
        Ide::Vscodium => "VSCodium.exe",
        Ide::Cursor => "Cursor.exe",
        Ide::Windsurf => "Windsurf.exe",
        Ide::Zed => "Zed.exe",
        Ide::SublimeText => "sublime_text.exe",
        Ide::Phpstorm => "phpstorm64.exe",
        Ide::Webstorm => "webstorm64.exe",
        Ide::Goland => "goland64.exe",
        Ide::Rustrover => "rustrover64.exe",
        Ide::IntellijIdea => "idea64.exe",
    }
}

fn registered(exe: &str) -> Option<PathBuf> {
    let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .find_map(|hive| {
            let value: OsString = RegKey::predef(hive)
                .open_subkey(&key)
                .ok()?
                .get_value("")
                .ok()?;
            let path = PathBuf::from(value);
            (path.is_absolute() && path.is_file() && path.file_name()?.eq_ignore_ascii_case(exe))
                .then_some(path)
        })
}

fn installed(ide: Ide, root: &Path) -> Option<PathBuf> {
    if !root.is_absolute() {
        return None;
    }
    let exe = executable(ide);
    let path = match ide {
        Ide::Vscode => root.join("Microsoft VS Code").join(exe),
        Ide::Vscodium | Ide::Cursor | Ide::Windsurf | Ide::Zed | Ide::SublimeText => {
            root.join(ide.display_name()).join(exe)
        }
        _ => {
            return [root.join("JetBrains"), root.to_owned()]
                .into_iter()
                .flat_map(|dir| installations(&dir, ide.display_name()))
                .map(|dir| dir.join("bin").join(exe))
                .find(|path| path.is_file());
        }
    };
    path.is_file().then_some(path)
}

pub(super) fn command(ide: Ide) -> Option<Command> {
    let exe = executable(ide);
    if let Some(path) = registered(exe) {
        return Some(silent_cmd(path));
    }

    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let mut roots = local
        .into_iter()
        .flat_map(|root| {
            [
                root.join("Programs"),
                root.join("JetBrains/Toolbox/apps"),
                root,
            ]
        })
        .chain(
            ["ProgramFiles", "ProgramFiles(x86)"]
                .into_iter()
                .filter_map(env::var_os)
                .map(PathBuf::from),
        );
    if let Some(path) = roots.find_map(|root| installed(ide, &root)) {
        return Some(silent_cmd(path));
    }

    path_directories()
        .into_iter()
        .find_map(|dir| from_path(ide, &dir))
        .map(silent_cmd)
}

fn from_path(ide: Ide, dir: &Path) -> Option<PathBuf> {
    let exe = executable(ide);
    let cli = ide.cli_command();
    let direct = [dir.join(exe), dir.join(format!("{cli}.exe"))];
    if let Some(path) = direct.into_iter().find(|p| p.is_file()) {
        return Some(path);
    }

    // Only consult the parent of an Electron bin folder with the matching
    // launcher. The executable is required and the script is never run.
    if matches!(
        ide,
        Ide::Vscode | Ide::Vscodium | Ide::Cursor | Ide::Windsurf
    ) && dir.ends_with("bin")
        && dir.join(format!("{cli}.cmd")).is_file()
    {
        let path = dir.parent()?.join(exe);
        return path.is_file().then_some(path);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn unrelated_path_parents_and_orphaned_scripts_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let editor = dir.path().join("Code.exe");
        fs::write(&editor, "editor").unwrap();
        assert_eq!(from_path(Ide::Vscode, &bin), None);
        fs::write(bin.join("code.cmd"), "").unwrap();
        assert_eq!(from_path(Ide::Vscode, &bin), Some(editor.clone()));
        fs::remove_file(editor).unwrap();
        assert_eq!(from_path(Ide::Vscode, &bin), None);
    }

    #[test]
    fn resolves_per_user_and_versioned_installations_without_command_shims() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (ide, folder) in [
            (Ide::Vscode, "Microsoft VS Code"),
            (Ide::Cursor, "Cursor"),
            (Ide::Zed, "Zed"),
            (Ide::Goland, "GoLand/bin"),
            (Ide::Phpstorm, "JetBrains/PhpStorm 2026.1/bin"),
            (Ide::IntellijIdea, "JetBrains/IntelliJ IDEA 2026.2/bin"),
        ] {
            let bin = root.join(folder);
            fs::create_dir_all(&bin).unwrap();
            fs::write(bin.join(format!("{}.cmd", ide.cli_command())), "").unwrap();
            assert_eq!(installed(ide, root), None);
            let path = bin.join(executable(ide));
            fs::write(&path, "editor").unwrap();
            assert_eq!(installed(ide, root), Some(path));
        }
    }
}
