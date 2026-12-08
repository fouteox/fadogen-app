//! The projects whose terminal runs the PHP of their pod.
//!
//! A project in Container mode runs its PHP in the PHP member of its pod:
//! on the line its row records, which the host need not have installed,
//! and against the database and the cache of the pod, which no PHP of the
//! host reaches. A `php`, `composer` or `artisan` run from a terminal in
//! such a project must reach that same PHP, so the app keeps an index of
//! these projects, which the shim reads at every run.
//!
//! The index is a sequence of fields, each ended by a NUL byte, the one
//! byte no path holds: a header naming the format, the Podman connection
//! the Engine is reached through, empty where the host runs the Engine
//! itself, then three fields per project: its root on the host, the same
//! root as the Engine names it, and the container of its PHP member.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

/// Name of the index, in the directory that holds the shim's own.
pub const INDEX_FILE: &str = "container-projects";

/// First field of the index: a shim never reads an index laid out by
/// another format.
const HEADER: &str = "fadogen-container-projects-1";

/// The variable, and its value, that keeps a run on the PHP of the host
/// whatever the project's mode: an explicit choice, since another PHP than
/// the pod's can resolve other Composer dependencies and reaches the
/// native database instead of the pod's.
pub const HOST_OVERRIDE: (&str, &str) = ("FADOGEN_PHP", "host");

/// The projects in Container mode, and how their Engine is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    /// `podman --connection` of the Engine, `None` where the host runs the
    /// Engine and `podman` reaches it directly.
    pub connection: Option<String>,
    pub projects: Vec<Project>,
}

/// A project in Container mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The project tree on the host, symbolic links resolved, as the
    /// current directory of a terminal names it.
    pub root: PathBuf,
    /// The same tree as the Engine names it, where the PHP member mounts
    /// it.
    pub engine_root: String,
    /// The container of the project's PHP member.
    pub container: String,
}

/// Where a run in a project of the index goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodRun<'a> {
    pub project: &'a Project,
    /// The current directory as the PHP member names it.
    pub workdir: String,
}

impl Index {
    /// The index as the shim reads it. A project whose root is not valid
    /// Unicode on a host that names paths in UTF-16 is left out: no run can
    /// be routed to it.
    pub fn render(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut field = |value: &[u8]| {
            bytes.extend_from_slice(value);
            bytes.push(0);
        };
        field(HEADER.as_bytes());
        field(self.connection.as_deref().unwrap_or_default().as_bytes());
        for project in &self.projects {
            let Some(root) = path_bytes(&project.root) else {
                continue;
            };
            field(&root);
            field(project.engine_root.as_bytes());
            field(project.container.as_bytes());
        }
        bytes
    }

    /// Reads an index [`Self::render`] wrote. `None` for any other
    /// content: another format, a truncated file, a field holding no
    /// value.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let body = bytes.strip_suffix(&[0])?;
        let mut fields = body.split(|byte| *byte == 0);
        if fields.next()? != HEADER.as_bytes() {
            return None;
        }
        let connection = std::str::from_utf8(fields.next()?).ok()?;
        let connection = (!connection.is_empty()).then(|| connection.to_string());
        let rest: Vec<&[u8]> = fields.collect();
        if !rest.len().is_multiple_of(3) {
            return None;
        }
        let projects = rest
            .chunks_exact(3)
            .map(|record| {
                let [root, engine_root, container] = record else {
                    unreachable!("chunks of three")
                };
                Some(Project {
                    root: path_from_bytes(root)?,
                    engine_root: non_empty(engine_root)?,
                    container: non_empty(container)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            connection,
            projects,
        })
    }

    /// The pod a run in `cwd` goes to, `None` when it stays on the host.
    /// The directories from `cwd` up are read in turn: the root of a
    /// project of the index sends the run to its pod, and a directory
    /// whose `.tool-versions` pins PHP, as `pins_php` tells, keeps it on
    /// the host, so a native project nested in a container one keeps its
    /// own PHP. The root of a container project holds a `.tool-versions`
    /// of its own, which the index outranks.
    pub fn route(&self, cwd: &Path, pins_php: impl Fn(&Path) -> bool) -> Option<PodRun<'_>> {
        for dir in cwd.ancestors() {
            if let Some(project) = self.projects.iter().find(|project| project.root == dir) {
                let relative = cwd.strip_prefix(dir).ok()?;
                return Some(PodRun {
                    project,
                    workdir: engine_path(&project.engine_root, relative)?,
                });
            }
            if pins_php(dir) {
                return None;
            }
        }
        None
    }
}

/// `relative` below `engine_root`, joined the way the Engine, a Linux
/// host, names paths. `None` for a component the Engine could not name.
fn engine_path(engine_root: &str, relative: &Path) -> Option<String> {
    let mut path = engine_root.trim_end_matches('/').to_string();
    if path.is_empty() {
        path.push('/');
    }
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        if !path.ends_with('/') {
            path.push('/');
        }
        path.push_str(name.to_str()?);
    }
    Some(path)
}

/// The arguments of `podman` that tell whether `container` runs: it prints
/// `true` when it does.
pub fn running_args(connection: Option<&str>, container: &str) -> Vec<OsString> {
    let mut args = connection_args(connection);
    args.extend(
        [
            "container",
            "inspect",
            "--format",
            "{{.State.Running}}",
            container,
        ]
        .map(OsString::from),
    );
    args
}

/// The arguments of `podman` that run `program` with `args` in the PHP
/// member of `run`, in its working directory, as the user the member runs
/// as. Standard input is always attached, so a script can be piped in; a
/// terminal is allocated when the run has one.
pub fn exec_args(
    connection: Option<&str>,
    run: &PodRun<'_>,
    tty: bool,
    program: &str,
    args: &[OsString],
) -> Vec<OsString> {
    let mut argv = connection_args(connection);
    argv.extend(["exec", "--interactive"].map(OsString::from));
    if tty {
        argv.push("--tty".into());
    }
    argv.extend([
        OsString::from("--workdir"),
        OsString::from(&run.workdir),
        OsString::from(&run.project.container),
        OsString::from(program),
    ]);
    argv.extend(args.iter().cloned());
    argv
}

fn connection_args(connection: Option<&str>) -> Vec<OsString> {
    connection
        .map(|name| vec![OsString::from("--connection"), OsString::from(name)])
        .unwrap_or_default()
}

fn non_empty(bytes: &[u8]) -> Option<String> {
    let value = std::str::from_utf8(bytes).ok()?;
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    Some(path.as_os_str().as_bytes().to_vec())
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Option<Vec<u8>> {
    path.to_str().map(|path| path.as_bytes().to_vec())
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    (!bytes.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    let path = std::str::from_utf8(bytes).ok()?;
    (!path.is_empty()).then(|| PathBuf::from(OsStr::new(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(root: &str, container: &str) -> Project {
        Project {
            root: PathBuf::from(root),
            engine_root: root.to_string(),
            container: container.to_string(),
        }
    }

    fn index() -> Index {
        Index {
            connection: Some("podman-machine-default".into()),
            projects: vec![
                project("/Users/dev/My Projects/shop", "fadogen-shop-php"),
                project("/Users/dev/blog", "fadogen-blog-php"),
            ],
        }
    }

    #[test]
    fn an_index_reads_back_as_written() {
        for index in [
            index(),
            Index {
                connection: None,
                projects: Vec::new(),
            },
        ] {
            assert_eq!(Index::parse(&index.render()), Some(index));
        }
    }

    #[test]
    fn an_index_of_another_format_or_cut_short_is_refused() {
        let rendered = index().render();
        assert_eq!(Index::parse(b""), None);
        assert_eq!(Index::parse(&rendered[..rendered.len() - 1]), None);
        let cut = rendered.len() - "fadogen-blog-php\0".len();
        assert_eq!(Index::parse(&rendered[..cut]), None);
        let mut other = b"fadogen-container-projects-2".to_vec();
        other.extend_from_slice(&rendered[HEADER.len()..]);
        assert_eq!(Index::parse(&other), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_root_that_is_not_utf8_reads_back_byte_for_byte() {
        use std::os::unix::ffi::OsStrExt;
        let root = PathBuf::from(OsStr::from_bytes(b"/srv/caf\xe9"));
        let index = Index {
            connection: None,
            projects: vec![Project {
                root: root.clone(),
                engine_root: "/srv/caf\u{fffd}".into(),
                container: "fadogen-cafe-php".into(),
            }],
        };
        assert_eq!(
            Index::parse(&index.render()).unwrap().projects[0].root,
            root
        );
    }

    #[test]
    fn a_run_below_a_container_project_goes_to_its_pod() {
        let index = index();
        let run = index
            .route(Path::new("/Users/dev/My Projects/shop/app/Models"), |_| {
                false
            })
            .expect("the shop runs in its pod");
        assert_eq!(run.project.container, "fadogen-shop-php");
        assert_eq!(run.workdir, "/Users/dev/My Projects/shop/app/Models");
        let root = index
            .route(Path::new("/Users/dev/blog"), |_| true)
            .expect("the index outranks the root's own .tool-versions");
        assert_eq!(root.workdir, "/Users/dev/blog");
    }

    #[test]
    fn the_workdir_follows_the_engine_naming_of_the_root() {
        let index = Index {
            connection: Some("podman-machine-default".into()),
            projects: vec![Project {
                root: PathBuf::from("/home/dev/shop"),
                engine_root: "/mnt/c/Users/dev/shop".into(),
                container: "fadogen-shop-php".into(),
            }],
        };
        let run = index
            .route(Path::new("/home/dev/shop/public"), |_| false)
            .unwrap();
        assert_eq!(run.workdir, "/mnt/c/Users/dev/shop/public");
    }

    #[test]
    fn a_run_elsewhere_or_in_a_nested_native_project_stays_on_the_host() {
        let index = index();
        assert_eq!(index.route(Path::new("/Users/dev"), |_| false), None);
        assert_eq!(
            index.route(Path::new("/Users/dev/blogs-archive"), |_| false),
            None
        );
        let nested = Path::new("/Users/dev/blog/packages/legacy");
        assert_eq!(index.route(&nested.join("src"), |dir| dir == nested), None);
    }

    #[test]
    fn podman_runs_the_program_in_the_member_through_the_connection() {
        let index = index();
        let run = index
            .route(Path::new("/Users/dev/blog"), |_| false)
            .unwrap();
        let args = [OsString::from("artisan"), OsString::from("migrate")];
        assert_eq!(
            exec_args(index.connection.as_deref(), &run, true, "php", &args),
            [
                "--connection",
                "podman-machine-default",
                "exec",
                "--interactive",
                "--tty",
                "--workdir",
                "/Users/dev/blog",
                "fadogen-blog-php",
                "php",
                "artisan",
                "migrate",
            ]
            .map(OsString::from)
        );
        assert_eq!(
            exec_args(None, &run, false, "composer", &[]),
            [
                "exec",
                "--interactive",
                "--workdir",
                "/Users/dev/blog",
                "fadogen-blog-php",
                "composer",
            ]
            .map(OsString::from)
        );
        assert_eq!(
            running_args(None, "fadogen-blog-php"),
            [
                "container",
                "inspect",
                "--format",
                "{{.State.Running}}",
                "fadogen-blog-php",
            ]
            .map(OsString::from)
        );
    }
}
