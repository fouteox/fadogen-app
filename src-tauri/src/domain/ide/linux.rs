use super::{installations, model::Ide, path_directories};
use crate::infra::command::silent_cmd;
use std::path::{Path, PathBuf};
use std::process::Command;

fn flatpak_ids(ide: Ide) -> &'static [&'static str] {
    match ide {
        Ide::Vscode => &["com.visualstudio.code"],
        Ide::Vscodium => &["com.vscodium.codium"],
        Ide::Cursor | Ide::Windsurf => &[],
        Ide::Zed => &["dev.zed.Zed"],
        Ide::SublimeText => &["com.sublimetext.three"],
        Ide::Phpstorm => &["com.jetbrains.PhpStorm"],
        Ide::Webstorm => &["com.jetbrains.WebStorm"],
        Ide::Goland => &["com.jetbrains.GoLand"],
        Ide::Rustrover => &["com.jetbrains.RustRover"],
        Ide::IntellijIdea => &[
            "com.jetbrains.IntelliJ-IDEA-Ultimate",
            "com.jetbrains.IntelliJ-IDEA-Community",
        ],
    }
}

fn executable(path: &Path) -> bool {
    path.is_absolute() && which::which(path).is_ok()
}

fn find(ide: Ide, bin: &[PathBuf], apps: &[PathBuf], flatpak: &[PathBuf]) -> Option<PathBuf> {
    let cli = ide.cli_command();
    for dir in bin {
        // /usr/sbin/zed is the ZFS Event Daemon.
        if ide == Ide::Zed && dir.ends_with("sbin") {
            continue;
        }
        let path = dir.join(cli);
        if executable(&path) {
            return Some(path);
        }
        if ide == Ide::IntellijIdea {
            for launcher in [
                "intellij-idea",
                "intellij-idea-ultimate",
                "intellij-idea-community",
            ] {
                let path = dir.join(launcher);
                if executable(&path) {
                    return Some(path);
                }
            }
        }
    }

    for root in apps {
        let launcher = match ide {
            Ide::SublimeText => "sublime_text/sublime_text",
            Ide::Zed => "zed.app/bin/zed",
            Ide::Vscodium => "vscodium/bin/codium",
            Ide::Vscode => "visual-studio-code/bin/code",
            Ide::Windsurf => "windsurf/windsurf",
            Ide::Cursor => "cursor/cursor",
            Ide::Phpstorm | Ide::Webstorm | Ide::Goland | Ide::Rustrover | Ide::IntellijIdea => {
                for app in installations(root, cli) {
                    let path = app.join("bin").join(cli);
                    for launcher in [path.clone(), path.with_extension("sh")] {
                        if executable(&launcher) {
                            return Some(launcher);
                        }
                    }
                }
                continue;
            }
        };
        let path = root.join(launcher);
        if executable(&path) {
            return Some(path);
        }
    }
    // Invoke Flatpak's own exported launcher so file forwarding and the
    // application's declared options are respected.
    flatpak
        .iter()
        .flat_map(|root| {
            flatpak_ids(ide)
                .iter()
                .map(move |id| root.join("exports/bin").join(id))
        })
        .find(|path| executable(path))
}

pub(super) fn command(ide: Ide) -> Option<Command> {
    let mut bin = path_directories();
    let mut apps = Vec::new();
    let mut flatpak = Vec::new();
    if let Some(home) = dirs::home_dir() {
        bin.push(home.join(".local/bin"));
        apps.push(home.join(".local"));
    }
    if let Some(data) = dirs::data_local_dir() {
        bin.push(data.join("JetBrains/Toolbox/scripts"));
        apps.push(data.join("JetBrains/Toolbox/apps"));
        flatpak.push(data.join("flatpak"));
    }
    bin.extend(
        [
            "/usr/local/bin",
            "/usr/bin",
            "/snap/bin",
            "/var/lib/snapd/snap/bin",
        ]
        .map(PathBuf::from),
    );
    apps.push("/opt".into());
    flatpak.push("/var/lib/flatpak".into());
    find(ide, &bin, &apps, &flatpak).map(silent_cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    fn install(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\nprintf '%s' \"$1\"\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn only_executable_files_count_and_a_broken_path_does_not_mask_an_installation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bins = ["one", "two", "three", "four"].map(|name| root.join(name));
        fs::create_dir_all(bins[0].join("code")).unwrap();
        fs::create_dir_all(&bins[1]).unwrap();
        fs::write(bins[1].join("code"), "not executable").unwrap();
        fs::create_dir_all(&bins[2]).unwrap();
        symlink(root.join("gone"), bins[2].join("code")).unwrap();
        assert_eq!(find(Ide::Vscode, &bins, &[], &[]), None);
        let path = bins[3].join("code");
        install(&path);
        assert_eq!(find(Ide::Vscode, &bins, &[], &[]), Some(path.clone()));
        fs::remove_file(path).unwrap();
        assert_eq!(find(Ide::Vscode, &bins, &[], &[]), None);
    }

    #[test]
    fn each_editor_can_open_a_project_with_spaces_as_one_argument() {
        let dir = tempfile::tempdir().unwrap();
        for ide in Ide::ALL {
            let bin = dir.path().join(ide.cli_command());
            install(&bin);
            let path = find(*ide, &[dir.path().into()], &[], &[]).unwrap();
            assert_eq!(path, bin);
            let result = silent_cmd(path).arg("/tmp/shop & site").output().unwrap();
            assert!(result.status.success());
            assert_eq!(result.stdout, b"/tmp/shop & site");
        }
    }

    #[test]
    fn versioned_toolbox_apps_flatpaks_and_snap_launchers_need_no_shell_path() {
        let dir = tempfile::tempdir().unwrap();
        let apps = [dir.path().to_owned()];
        let path = dir.path().join("PhpStorm-2026.1/bin/phpstorm.sh");
        install(&path);
        assert_eq!(find(Ide::Phpstorm, &[], &apps, &[]), Some(path));
        let path = dir.path().join("exports/bin/com.jetbrains.GoLand");
        install(&path);
        assert_eq!(find(Ide::Goland, &[], &[], &apps), Some(path));
        let path = dir.path().join("intellij-idea-community");
        install(&path);
        assert_eq!(find(Ide::IntellijIdea, &apps, &[], &[]), Some(path));
        install(&dir.path().join("sbin/zed"));
        assert_eq!(find(Ide::Zed, &[dir.path().join("sbin")], &[], &[]), None);
    }
}
