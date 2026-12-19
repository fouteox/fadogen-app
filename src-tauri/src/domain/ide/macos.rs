use super::model::Ide;
use crate::infra::command::silent_cmd;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};
use std::{path::PathBuf, process::Command};

fn bundle_ids(ide: Ide) -> &'static [&'static str] {
    match ide {
        Ide::Vscode => &["com.microsoft.VSCode"],
        Ide::Vscodium => &["com.vscodium"],
        Ide::Cursor => &["com.todesktop.230313mzl4w4u92"],
        Ide::Windsurf => &["com.exafunction.windsurf"],
        Ide::Zed => &["dev.zed.Zed"],
        Ide::SublimeText => &["com.sublimetext.4", "com.sublimetext.3"],
        Ide::Phpstorm => &["com.jetbrains.PhpStorm"],
        Ide::Webstorm => &["com.jetbrains.WebStorm"],
        Ide::Goland => &["com.jetbrains.goland"],
        Ide::Rustrover => &["com.jetbrains.rustrover"],
        Ide::IntellijIdea => &["com.jetbrains.intellij", "com.jetbrains.intellij.ce"],
    }
}

fn application(ide: Ide, url: &NSURL, identifier: &NSString) -> Option<PathBuf> {
    let path = url.to_file_path()?;
    if path
        .iter()
        .any(|part| part == ".Trash" || part == ".Trashes")
    {
        return None;
    }
    let bundle = NSBundle::bundleWithURL(url)?;
    if bundle.bundleIdentifier().as_deref() != Some(identifier) {
        return None;
    }
    // Successor products can retain these bundle IDs after renaming.
    if matches!(ide, Ide::Cursor | Ide::Windsurf) {
        let name = bundle.objectForInfoDictionaryKey(&NSString::from_str("CFBundleName"))?;
        if name.downcast_ref::<NSString>()?.to_string() != ide.display_name() {
            return None;
        }
    }
    let binary = bundle.executableURL()?.to_file_path()?;
    (binary.is_absolute() && which::which(binary).is_ok()).then_some(path)
}

// Launch Services tracks bundles outside /Applications too. A CLI shim, a
// stale registration or an app in the Trash does not prove installation.
pub(super) fn command(ide: Ide) -> Option<Command> {
    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        for id in bundle_ids(ide) {
            let identifier = NSString::from_str(id);
            let applications = workspace.URLsForApplicationsWithBundleIdentifier(&identifier);
            for url in applications.iter() {
                if let Some(path) = application(ide, &url, &identifier) {
                    let mut open = silent_cmd("/usr/bin/open");
                    open.arg("-a").arg(path).arg("--");
                    return Some(open);
                }
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn only_a_matching_bundle_with_a_working_executable_is_offered() {
        let root = tempfile::tempdir().unwrap();
        let id = NSString::from_str("dev.fadogen.Editor");
        for name in ["Editor.app", ".Trash/Editor.app"] {
            let app = root.path().join(name);
            let contents = app.join("Contents");
            fs::create_dir_all(contents.join("MacOS")).unwrap();
            fs::write(
                contents.join("Info.plist"),
                r#"<?xml version="1.0" encoding="UTF-8"?>
                <plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>dev.fadogen.Editor</string>
                <key>CFBundleName</key><string>Cursor</string>
                <key>CFBundleExecutable</key><string>Editor</string>
                <key>CFBundlePackageType</key><string>APPL</string>
                </dict></plist>"#,
            )
            .unwrap();
            let executable = contents.join("MacOS/Editor");
            fs::write(&executable, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
            let url = NSURL::from_directory_path(&app).unwrap();
            assert_eq!(
                application(Ide::Cursor, &url, &NSString::from_str("other")),
                None
            );
            assert_eq!(application(Ide::Windsurf, &url, &id), None);
            assert_eq!(
                application(Ide::Cursor, &url, &id),
                (name == "Editor.app").then_some(app)
            );
            fs::remove_file(executable).unwrap();
            assert_eq!(application(Ide::Cursor, &url, &id), None);
        }
    }
}
