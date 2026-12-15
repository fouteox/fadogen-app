//! Caddy gets two independent documents. Nothing from a child process,
//! including its exit reason, is ever interpolated into the public one.
use super::Status;
use crate::infra::{files::{Mode, install_file}, paths};
use std::path::PathBuf;
use std::{fs, io};

pub(crate) struct Pages {
    pub dir: PathBuf,
}

impl Pages {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn project(id: &str) -> crate::infra::error::Result<Self> {
        use sha2::{Digest, Sha256};
        let key = format!("{:x}", Sha256::digest(id.as_bytes()));
        Ok(Self::new(paths::caddy_projects_dir()?.join("waiting").join(key)))
    }

    pub fn publish(&self, status: Option<&Status>, output: &[String]) -> io::Result<()> {
        let marker = self.dir.join("ready");
        if matches!(status, Some(Status::Running)) {
            install_file(&marker, b"ready", Mode::Regular)?;
            return Ok(());
        }
        match fs::remove_file(marker) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let title = match status {
            None => "Not started",
            Some(Status::Exited { .. }) => "Stopped with an error",
            Some(_) => "Compiling",
        };
        let page = format!(r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="refresh" content="2"><title>{title} · Fadogen</title><style>body{{color-scheme:light dark;font:1rem system-ui;max-width:60rem;margin:12vh auto;padding:1rem}}pre{{white-space:pre-wrap;overflow-wrap:anywhere}}</style><body>Fadogen<h1>{title}</h1>"#);
        install_file(&self.dir.join("public.html"), page.as_bytes(), Mode::Regular)?;
        let mut lines = output.join("\n");
        if let Some(Status::Exited { reason }) = status {
            lines.push('\n');
            lines.push_str(reason);
        }
        let escaped = lines.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let local = format!("{page}<pre>{escaped}</pre>");
        install_file(&self.dir.join("local.html"), local.as_bytes(), Mode::Regular)?;
        Ok(())
    }
}
