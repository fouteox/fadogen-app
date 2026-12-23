//! The index of the projects and their mode, which the `php` shim reads to
//! run a terminal's PHP in the pod of a project in Container mode, and on
//! the host in a project in Native mode, nested in the tree of a Container
//! one or not ([`fadogen_shim::projects`]).
//!
//! It is rewritten whole from the projects' rows, never edited: at launch,
//! after every creation, per-project mode gesture and deletion, so an index
//! a crash left behind converges at the next of them.

use std::path::{Path, PathBuf};

use fadogen_shim::projects::{self as shim, Index, Php};

use crate::domain::projects::{DevMode, Project};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mode::engine::Platform;
use crate::domain::services::mode::projects::slug_from_local_url;
use crate::domain::units::catalog;
use crate::infra::files::{Mode, install_file};
use crate::infra::paths;
use crate::infra::podman::{Channel, DEFAULT_MACHINE_NAME};

/// The index of `projects` on `platform`: every project, a Native one on
/// the host, a Container one in its PHP member whatever the state of its
/// pod, the shim saying so when the member does not run. A Container
/// project whose tree the platform cannot name in the Engine, or whose
/// slug cannot be read, has no member and is left out.
pub fn index_of(projects: &[Project], platform: Platform) -> Index {
    let connection = match platform.podman_channel() {
        Channel::Machine => Some(DEFAULT_MACHINE_NAME.to_string()),
        Channel::Local => None,
    };
    let projects = projects
        .iter()
        .filter_map(|project| {
            let root = Path::new(&project.path);
            let php = match project.mode {
                DevMode::Native => Php::Host,
                DevMode::Container if project.server.is_compiled() => Php::Host,
                DevMode::Container => Php::Pod {
                    engine_root: platform.machine_path(root).ok()?,
                    container: catalog::project_php_container_name(
                        &slug_from_local_url(project).ok()?,
                    ),
                },
            };
            Some(shim::Project {
                root: as_a_terminal_names_it(root),
                php,
            })
        })
        .collect();
    Index {
        connection,
        projects,
    }
}

/// `root` as the current directory of a terminal inside it names it: with
/// its symbolic links resolved on a Unix host, whose `getcwd` reports the
/// physical path, as `/private/tmp` for `/tmp` on macOS. Kept as it is when
/// it cannot be resolved, and on Windows, whose resolved form is the
/// verbatim `\\?\` one no terminal shows.
fn as_a_terminal_names_it(root: &Path) -> PathBuf {
    #[cfg(unix)]
    if let Ok(resolved) = std::fs::canonicalize(root) {
        return resolved;
    }
    root.to_path_buf()
}

/// Rewrites the index from `projects`, every row of the database.
pub fn write(projects: &[Project]) -> Result<()> {
    let path = paths::project_index()?;
    write_to(&path, projects, Platform::current())
}

fn write_to(path: &Path, projects: &[Project], platform: Platform) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    install_file(path, &index_of(projects, platform).render(), Mode::Regular).map_err(|e| {
        ServiceError::InitFailed(format!(
            "the index of the projects was not written to {}: {e}",
            path.display()
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str, path: &str, mode: DevMode) -> Project {
        Project {
            id: format!("{name}-id"),
            path: path.into(),
            name: name.into(),
            local_url: format!("https://{name}.dev.localhost"),
            php_version: "8.4".into(),
            watched_directory_id: None,
            mode,
            mode_notice_acknowledged: false,
            sharing_password: None,
            sharing_password_hash: None,
            container_port: None,
            octane_port: None,
            octane_admin_port: None,
            process_port: None,
            manual_port: None,
            server: crate::domain::projects::server::ProjectServer::Php,
            container_born_on: false,
            octane: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn the_index_lists_each_project_where_it_runs_php() {
        // Trees that do not exist keep their path, as they would on a host
        // where no link leads to them.
        let shop = crate::domain::units::model::test_tree("/Users/dev/My Projects/shop");
        let admin = shop.join("packages").join("admin");
        let mut on_default = project("admin", &admin.display().to_string(), DevMode::Native);
        on_default.php_version = crate::domain::projects::model::VERSION_DEFAULT.into();
        let projects = [
            project("shop", &shop.display().to_string(), DevMode::Container),
            on_default,
        ];
        let index = index_of(&projects, Platform::MACOS_ARM64);
        assert_eq!(index.connection.as_deref(), Some("podman-machine-default"));
        assert_eq!(
            index.projects,
            vec![
                shim::Project {
                    root: shop.clone(),
                    php: Php::Pod {
                        engine_root: shop.display().to_string(),
                        container: "fadogen-shop-php".into(),
                    },
                },
                shim::Project {
                    root: admin,
                    php: Php::Host,
                },
            ]
        );
    }

    #[test]
    fn a_host_running_the_engine_reaches_it_without_a_connection() {
        let linux = Platform {
            os: "linux",
            arch: "x86_64",
        };
        let projects = [project("shop", "/home/dev/shop", DevMode::Container)];
        assert_eq!(index_of(&projects, linux).connection, None);
    }

    #[test]
    fn the_engine_root_follows_the_naming_of_the_platform() {
        let windows = Platform {
            os: "windows",
            arch: "x86_64",
        };
        // The naming reads the text of the path, so a Windows tree is
        // named on any host the tests run on.
        let projects = [project("shop", r"C:\Users\dev\shop", DevMode::Container)];
        let index = index_of(&projects, windows);
        assert_eq!(
            index.projects[0].php,
            Php::Pod {
                engine_root: "/mnt/c/Users/dev/shop".into(),
                container: "fadogen-shop-php".into(),
            }
        );
        assert_eq!(index.projects[0].root, Path::new(r"C:\Users\dev\shop"));
    }

    #[cfg(unix)]
    #[test]
    fn the_root_is_named_as_a_terminal_inside_it_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let projects = [project(
            "shop",
            &link.display().to_string(),
            DevMode::Container,
        )];
        let index = index_of(&projects, Platform::MACOS_ARM64);
        assert_eq!(
            index.projects[0].root,
            std::fs::canonicalize(&real).unwrap()
        );
        assert_eq!(
            index.projects[0].php,
            Php::Pod {
                engine_root: link.display().to_string(),
                container: "fadogen-shop-php".into(),
            }
        );
    }

    #[test]
    fn the_written_index_is_the_one_the_shim_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shell").join(shim::INDEX_FILE);
        let projects = [project("shop", "/Users/dev/shop", DevMode::Container)];
        write_to(&path, &projects, Platform::MACOS_ARM64).unwrap();
        assert_eq!(
            Index::parse(&std::fs::read(&path).unwrap()),
            Some(index_of(&projects, Platform::MACOS_ARM64))
        );
        // A project leaving the Container mode runs on the host again.
        write_to(
            &path,
            &[project("shop", "/Users/dev/shop", DevMode::Native)],
            Platform::MACOS_ARM64,
        )
        .unwrap();
        assert_eq!(
            Index::parse(&std::fs::read(&path).unwrap())
                .unwrap()
                .projects[0]
                .php,
            Php::Host
        );
    }
}
