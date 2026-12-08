//! The first commit of a generated project, written in process: generation
//! needs no git binary, which a Mac without the Command Line Tools answers
//! with the installer of Xcode and Windows does not ship (issue #434).

use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::domain::projects::error::ProjectError;

type Result<T> = crate::domain::projects::error::Result<T>;

/// What gitoxide reports, whatever the call that failed.
type GitResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The identity of the first commit, fixed so that generation never depends
/// on a `user.name` or `user.email` the user may not have configured.
const AUTHOR_NAME: &str = "Fadogen";
const AUTHOR_EMAIL: &str = "fadogen@localhost";
const MESSAGE: &str = "Initial commit";

/// Initializes a repository in `project_path` and commits its tree under
/// the identity above, as `git init`, `git add .` and `git commit` would.
pub async fn git_init(project_path: &Path) -> Result<()> {
    let project = project_path.to_path_buf();
    tokio::task::spawn_blocking(move || initial_commit(&project))
        .await
        .map_err(|e| failed(format!("Task join error: {e}")))?
        .map(|_| ())
        .map_err(|e| failed(e.to_string()))
}

fn failed(detail: String) -> ProjectError {
    ProjectError::GenerationFailed {
        step: "git".into(),
        detail,
    }
}

/// The three gestures, returning the tree the commit records.
///
/// The configuration is read as git reads it, the user's own included:
/// `init.defaultBranch` names the branch and `core.excludesFile` adds its
/// patterns. Each file goes through the filters `git add` applies, the
/// line endings `.gitattributes` and `core.autocrlf` ask for among them,
/// and the index is written from the commit with the stat of every file,
/// so `git status` finds the tree clean.
fn initial_commit(project: &Path) -> GitResult<gix::ObjectId> {
    commit_worktree(&gix::init(project)?, project)
}

/// Stages the whole worktree of `repo`, at `project`, and commits it.
fn commit_worktree(repo: &gix::Repository, project: &Path) -> GitResult<gix::ObjectId> {
    let (mut pipeline, index) = repo.filter_pipeline(None)?;
    // Every untracked file, one by one: an ignored directory is never
    // entered, and a nested repository is reported as one entry, which
    // the pipeline records as its checked out commit, as `git add` does.
    let options = repo
        .dirwalk_options()?
        .emit_untracked(gix::dir::walk::EmissionMode::Matching)
        .emit_ignored(None)
        .recurse_repositories(false);
    let mut walk = gix::dir::walk::delegate::Collect::default();
    repo.dirwalk(
        &index,
        None::<&str>,
        &AtomicBool::new(false),
        options,
        &mut walk,
    )?;
    let mut tree = repo.edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))?;
    for (entry, _) in walk.into_entries_by_path() {
        let path = entry.rela_path;
        if let Some((id, kind, _)) = pipeline.worktree_file_to_object(path.as_ref(), &index)? {
            tree.upsert(&path, kind, id)?;
        }
    }
    let tree = tree.write()?.detach();

    let signature = gix::actor::Signature {
        name: AUTHOR_NAME.into(),
        email: AUTHOR_EMAIL.into(),
        time: gix::date::Time::now_local_or_utc(),
    };
    let mut time = gix::date::parse::TimeBuf::default();
    let signature = signature.to_ref(&mut time);
    repo.commit_as(
        signature,
        signature,
        "HEAD",
        MESSAGE,
        tree,
        None::<gix::ObjectId>,
    )?;

    let mut index = repo.index_from_tree(&tree)?;
    for (entry, path) in index.entries_mut_with_paths() {
        let file = project.join(gix::path::from_bstr(path)?);
        let metadata = gix::index::fs::Metadata::from_path_no_follow(&file)?;
        entry.stat = gix::index::entry::Stat::from_fs(&metadata)?;
    }
    index.write(Default::default(), Default::default())?;
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A tree shaped like a generated project: excluded dependencies, a
    /// directory that ignores its own content, line endings that
    /// `.gitattributes` normalizes, an executable, a binary file, a name
    /// with a space and an accent.
    fn generated_tree(root: &Path) {
        let write = |path: &str, content: &[u8]| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        };
        write(".gitignore", b"/vendor\n/node_modules\n.env\n*.log\n");
        write(".gitattributes", b"* text=auto eol=lf\n*.png binary\n");
        write("vendor/laravel/framework.php", b"<?php\n");
        write("node_modules/vite/index.js", b"export {}\n");
        write(".env", b"APP_KEY=secret\n");
        write("storage/logs/laravel.log", b"log\n");
        write("storage/framework/cache/.gitignore", b"*\n!.gitignore\n");
        write("storage/framework/cache/data", b"cached\n");
        write(
            "app/Http/Controller.php",
            b"<?php\r\nclass Controller {}\r\n",
        );
        write("artisan", b"#!/usr/bin/env php\n<?php\n");
        write("public/logo.png", b"\x89PNG\r\n\x1a\n\x00\x01");
        write("resources/views/a view \u{e9}.blade.php", b"<div></div>\n");
        std::fs::create_dir_all(root.join("empty")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let artisan = root.join("artisan");
            std::fs::set_permissions(&artisan, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("artisan", root.join("console")).unwrap();
        }
    }

    /// `git` confined to `repo`, its configuration reduced to `config`.
    fn git(repo: &Path, config: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_CONFIG_GLOBAL", config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .expect("git runs where this test runs");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// [`initial_commit`] on a repository that reads no configuration but
    /// `config`, as the reference runs of `git` read none but theirs.
    fn commit_with_config(project: &Path, config: &[&str]) -> gix::ObjectId {
        let repo: gix::Repository = gix::ThreadSafeRepository::init_opts(
            project,
            gix::create::Kind::WithWorktree,
            gix::create::Options::default(),
            gix::open::Options::isolated().config_overrides(config.iter().copied()),
        )
        .unwrap()
        .into();
        commit_worktree(&repo, project).unwrap()
    }

    #[test]
    fn the_commit_records_the_tree_git_add_records() {
        let scratch = tempfile::tempdir().unwrap();
        let config = scratch.path().join("gitconfig");
        std::fs::write(&config, "").unwrap();
        let ours = scratch.path().join("ours");
        let theirs = scratch.path().join("theirs");
        generated_tree(&ours);
        generated_tree(&theirs);

        let tree = commit_with_config(&ours, &[]);

        git(&theirs, &config, &["init", "--quiet"]);
        git(&theirs, &config, &["add", "."]);
        git(
            &theirs,
            &config,
            &[
                "-c",
                "user.name=Fadogen",
                "-c",
                "user.email=fadogen@localhost",
                "commit",
                "--quiet",
                "--message",
                "Initial commit",
            ],
        );
        assert_eq!(
            git(&theirs, &config, &["rev-parse", "HEAD^{tree}"]).trim(),
            tree.to_string()
        );
        assert_eq!(
            git(&ours, &config, &["rev-parse", "HEAD^{tree}"]).trim(),
            tree.to_string()
        );
    }

    #[test]
    fn git_finds_the_tree_clean_and_the_repository_sound() {
        let scratch = tempfile::tempdir().unwrap();
        let config = scratch.path().join("gitconfig");
        std::fs::write(&config, "").unwrap();
        let project = scratch.path().join("project");
        generated_tree(&project);

        commit_with_config(&project, &[]);

        assert_eq!(git(&project, &config, &["status", "--porcelain"]), "");
        git(&project, &config, &["fsck", "--strict", "--no-progress"]);
        assert_eq!(
            git(
                &project,
                &config,
                &["log", "--format=%an <%ae>|%cn <%ce>|%s"]
            )
            .trim(),
            "Fadogen <fadogen@localhost>|Fadogen <fadogen@localhost>|Initial commit"
        );
        let tracked = git(&project, &config, &["ls-files"]);
        assert!(tracked.contains("storage/framework/cache/.gitignore"));
        for excluded in ["vendor/", "node_modules/", ".env", ".log", "cache/data"] {
            assert!(!tracked.contains(excluded), "{excluded} is tracked");
        }
    }

    #[test]
    fn the_commit_follows_the_configuration_as_git_does() {
        // No identity is needed, and a configured one is not taken; the
        // default branch and the excludes file are.
        let scratch = tempfile::tempdir().unwrap();
        let config = scratch.path().join("gitconfig");
        std::fs::write(&config, "").unwrap();
        let excludes = scratch.path().join("excludes");
        std::fs::write(&excludes, "*.swp\n").unwrap();
        let excludes_file = format!(
            "core.excludesFile={}",
            excludes.display().to_string().replace('\\', "/")
        );
        let project = scratch.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("README.md"), "hi\n").unwrap();
        std::fs::write(project.join(".README.md.swp"), "swap").unwrap();

        commit_with_config(
            &project,
            &[
                "user.useConfigOnly=true",
                "user.name=Someone",
                "user.email=someone@example.com",
                "init.defaultBranch=trunk",
                &excludes_file,
            ],
        );

        assert_eq!(
            git(&project, &config, &["branch", "--show-current"]).trim(),
            "trunk"
        );
        assert_eq!(git(&project, &config, &["ls-files"]), "README.md\n");
        assert_eq!(
            git(&project, &config, &["log", "--format=%an <%ae>"]).trim(),
            "Fadogen <fadogen@localhost>"
        );
    }

    #[tokio::test]
    async fn a_tree_that_cannot_be_initialized_fails_the_git_step() {
        let scratch = tempfile::tempdir().unwrap();
        let file = scratch.path().join("not a directory");
        std::fs::write(&file, "").unwrap();

        let error = git_init(&file).await.unwrap_err();

        assert!(matches!(
            error,
            ProjectError::GenerationFailed { ref step, .. } if step == "git"
        ));
    }
}
