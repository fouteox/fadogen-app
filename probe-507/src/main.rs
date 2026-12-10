//! Measures what Windows lets a PHP update do to a version directory whose
//! executable runs. Temporary, removed before the pull request merges.

use std::fs;
use std::path::Path;
use std::process::Command;

fn listing(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    names
}

fn version_dir(root: &Path, name: &str) -> std::path::PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("ext")).unwrap();
    fs::copy(r"C:\Windows\System32\PING.EXE", dir.join("php-cgi.exe")).unwrap();
    fs::write(dir.join("php.exe"), b"cli").unwrap();
    fs::write(dir.join("ext").join("php_x.dll"), b"ext").unwrap();
    dir
}

fn main() {
    let root = std::env::temp_dir().join("probe-507");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    // 1. Rename of the directory whose executable runs, and back.
    let dir = version_dir(&root, "php84");
    let mut child = Command::new(dir.join("php-cgi.exe"))
        .args(["-n", "120", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let aside = root.join("php84.old");
    let renamed = fs::rename(&dir, &aside);
    println!("FACT rename running dir: {renamed:?}");
    if renamed.is_ok() {
        println!("FACT child still running after dir rename: {:?}", child.try_wait());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("php.exe"), b"new").unwrap();
        println!("FACT new dir in place: {:?}", listing(&dir));
        println!("FACT remove_dir_all of aside while running: {:?}", fs::remove_dir_all(&aside));
        println!("FACT aside left: {:?}", listing(&aside));
        println!("FACT root: {:?}", listing(&root));
    }

    // 2. Rename of the running executable alone.
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let dir = version_dir(&root, "php84");
    let mut child = Command::new(dir.join("php-cgi.exe"))
        .args(["-n", "120", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let exe_aside = dir.join("php-cgi.exe.old");
    println!("FACT rename running exe: {:?}", fs::rename(dir.join("php-cgi.exe"), &exe_aside));
    println!("FACT rename exe back: {:?}", fs::rename(&exe_aside, dir.join("php-cgi.exe")));

    // 3. Today's update: remove_dir_all of the directory whose executable runs.
    println!("FACT remove_dir_all running dir: {:?}", fs::remove_dir_all(&dir));
    println!("FACT left after remove_dir_all: {:?}", listing(&dir));
    println!("FACT left in ext: {:?}", listing(&dir.join("ext")));

    let _ = child.kill();
    let _ = child.wait();
    println!("FACT remove_dir_all once stopped: {:?}", fs::remove_dir_all(&dir));
}
