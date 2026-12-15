use serde::Deserialize;

#[derive(Deserialize)]
pub struct Release {
    stable: bool,
    files: Vec<File>,
}

#[derive(Deserialize)]
pub struct File {
    kind: String,
    os: String,
    arch: String,
    pub filename: String,
    pub sha256: String,
}

/// go.dev lists releases newest first. If the current stable release does
/// not support a target, do not silently install an older toolchain.
pub fn archive<'a>(releases: &'a [Release], os: &str, arch: &str) -> Option<&'a File> {
    releases
        .iter()
        .find(|release| release.stable)?
        .files
        .iter()
        .find(|file| file.kind == "archive" && file.os == os && file.arch == arch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_the_latest_stable_archive_matching_the_host() {
        let releases: Vec<Release> = serde_json::from_str(r#"[
            {"stable":false,"files":[{"kind":"archive","os":"linux","arch":"amd64","filename":"go1.28rc1.linux-amd64.tar.gz","sha256":"rc"}]},
            {"stable":true,"files":[
                {"kind":"source","os":"","arch":"","filename":"go1.27.5.src.tar.gz","sha256":"source"},
                {"kind":"archive","os":"linux","arch":"arm64","filename":"go1.27.5.linux-arm64.tar.gz","sha256":"arm"},
                {"kind":"archive","os":"linux","arch":"amd64","filename":"go1.27.5.linux-amd64.tar.gz","sha256":"current"}
            ]},
            {"stable":true,"files":[{"kind":"archive","os":"linux","arch":"amd64","filename":"go1.26.11.linux-amd64.tar.gz","sha256":"old"}]}
        ]"#).unwrap();
        let file = archive(&releases, "linux", "amd64").unwrap();
        assert_eq!(file.filename, "go1.27.5.linux-amd64.tar.gz");
        assert_eq!(file.sha256, "current");
        assert!(archive(&releases, "darwin", "amd64").is_none());
    }
}
