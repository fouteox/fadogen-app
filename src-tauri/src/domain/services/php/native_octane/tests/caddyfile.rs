use super::*;

/// The Caddyfile stub of laravel/octane 2.x,
/// `src/Commands/stubs/Caddyfile`, as a project installs it.
const OCTANE_2_STUB: &str = r#"{
	{$CADDY_GLOBAL_OPTIONS}

	admin {$CADDY_SERVER_ADMIN_HOST}:{$CADDY_SERVER_ADMIN_PORT}

	frankenphp {
		worker {
			file "{$APP_PUBLIC_PATH}/frankenphp-worker.php"
			{$CADDY_SERVER_WORKER_DIRECTIVE}
			{$CADDY_SERVER_WATCH_DIRECTIVES}
		}
	}
}

{$CADDY_EXTRA_CONFIG}

{$CADDY_SERVER_SERVER_NAME} {
	log {
		level {$CADDY_SERVER_LOG_LEVEL}
	}

	route {
		root * "{$APP_PUBLIC_PATH}"
		encode zstd br gzip

		{$CADDY_SERVER_EXTRA_DIRECTIVES}

		php_server {
			index frankenphp-worker.php
			try_files {path} frankenphp-worker.php
			resolve_root_symlink
		}
	}
}
"#;

fn stub_path() -> PathBuf {
    PathBuf::from("/projects/shop").join(OCTANE_STUB)
}

#[test]
fn the_caddyfile_binds_the_loopback_and_loads_frankenphp_extensions() {
    let rendered = render_caddyfile(
        OCTANE_2_STUB,
        &stub_path(),
        Path::new("/data/bin/php85/frankenphp/extensions"),
        true,
    )
    .expect("the stub of Octane 2 renders");
    let lines: Vec<&str> = rendered.lines().collect();
    let options = lines
        .iter()
        .position(|line| line.trim() == "{$CADDY_GLOBAL_OPTIONS}")
        .expect("the global options stay");
    assert_eq!(lines[options + 1], "\tdefault_bind 127.0.0.1 [::1]");
    // A host without an IPv6 loopback, where Caddy could not bind `[::1]`.
    let ipv4 = render_caddyfile(
        OCTANE_2_STUB,
        &stub_path(),
        Path::new("/data/bin/php85/frankenphp/extensions"),
        false,
    )
    .expect("the stub of Octane 2 renders");
    assert_eq!(
        ipv4.lines().nth(options + 1),
        Some("\tdefault_bind 127.0.0.1")
    );
    let block = lines
        .iter()
        .position(|line| *line == "\tfrankenphp {")
        .expect("the frankenphp block stays");
    assert_eq!(
        lines[block + 1],
        "\t\tphp_ini extension_dir `\"/data/bin/php85/frankenphp/extensions\"`"
    );
    // Nothing else changes: the two lines out, the stub is back.
    let restored: String = rendered
        .split_inclusive('\n')
        .filter(|line| !line.contains("default_bind") && !line.contains("php_ini extension_dir"))
        .collect();
    assert_eq!(restored, OCTANE_2_STUB);
}

#[test]
fn a_stub_without_either_line_is_refused_with_its_path() {
    let without_options = OCTANE_2_STUB.replace("\t{$CADDY_GLOBAL_OPTIONS}\n", "");
    let without_block = OCTANE_2_STUB.replace("\tfrankenphp {\n", "\tphp {\n");
    for stub in [without_options, without_block, String::new()] {
        let error = render_caddyfile(&stub, &stub_path(), Path::new("/ext"), true)
            .expect_err("a stub Fadogen cannot render around is refused");
        assert!(
            matches!(
                &error,
                ServiceError::OctaneCaddyfileUnusable { path } if path == &stub_path().display().to_string()
            ),
            "{error:?}"
        );
    }
}

#[test]
fn the_extension_directory_reaches_php_as_a_quoted_ini_string() {
    let rendered = render_caddyfile(
        OCTANE_2_STUB,
        &stub_path(),
        Path::new(r"C:\Users\Jean (Work) & Co!\o'brien\{$HOME}\ext"),
        true,
    )
    .expect("an odd directory renders");
    let line = rendered
        .lines()
        .find(|line| line.contains("php_ini extension_dir"))
        .expect("the directive is written");
    assert_eq!(
        line.trim(),
        r#"php_ini extension_dir `"C:\\Users\\Jean (Work) & Co!\\o'brien\\{\$HOME}\\ext"`"#
    );
    assert!(
        !rendered.contains("{$HOME}"),
        "Caddy would replace a {{$NAME}} with the environment"
    );
}

#[test]
fn an_extension_directory_caddy_cannot_read_literally_is_refused() {
    for directory in ["/data/odd`dir", "/data/odd\ndir"] {
        assert!(matches!(
            render_caddyfile(OCTANE_2_STUB, &stub_path(), Path::new(directory), true),
            Err(ServiceError::InvalidInput(_))
        ));
    }
}

#[test]
fn a_missing_stub_is_refused_with_its_path() {
    let project = tempfile::tempdir().expect("project tree");
    let target = project.path().join("rendered/Caddyfile");
    let error = write_caddyfile(project.path(), Path::new("/ext"), &target)
        .expect_err("a project without Octane installed has no stub");
    assert!(
        matches!(
            &error,
            ServiceError::OctaneCaddyfileUnusable { path }
                if path == &project.path().join(OCTANE_STUB).display().to_string()
        ),
        "{error:?}"
    );
    assert!(!target.exists());

    let stub = project.path().join(OCTANE_STUB);
    std::fs::create_dir_all(stub.parent().unwrap()).unwrap();
    std::fs::write(&stub, OCTANE_2_STUB).unwrap();
    write_caddyfile(project.path(), Path::new("/ext"), &target).expect("written");
    // The IPv6 loopback is bound where this host has one.
    let bind = if crate::domain::services::core::port_check::is_ipv6_loopback_bindable() {
        "\tdefault_bind 127.0.0.1 [::1]\n"
    } else {
        "\tdefault_bind 127.0.0.1\n"
    };
    assert!(std::fs::read_to_string(&target).unwrap().contains(bind));
}
