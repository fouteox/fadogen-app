use super::*;

#[test]
fn strips_backticks() {
    // A backtick would close the `root * `...`` token → must be removed.
    assert_eq!(escape_caddy_value("a`b"), "ab");
}

#[test]
fn strips_control_characters() {
    // Newlines/CR/tab must not survive, in a `#` comment a newline would
    // start a fresh directive line.
    let escaped = escape_caddy_value("a\nb\rc\td");
    assert!(!escaped.contains('\n'));
    assert!(!escaped.contains('\r'));
    assert!(!escaped.contains('\t'));
}

#[test]
fn preserves_backslashes_and_quotes() {
    // Inside backticks these are literal; keeping them preserves Windows paths.
    let value = r#"C:\Users\me\my "app""#;
    assert_eq!(escape_caddy_value(value), value);
}

#[test]
fn leaves_plain_values_untouched() {
    assert_eq!(escape_caddy_value("/Users/me/my-app"), "/Users/me/my-app");
}

const CERT: &str = "/Users/me/fadogen/ca.pem";
const KEY: &str = "/Users/me/fadogen/ca.key";
const SERVER: ServerCertificate<'static> = ServerCertificate {
    cert: "/Users/me/fadogen/server.crt",
    key: "/Users/me/fadogen/server.key",
};
const MAILPIT_BLOCK: &str = "reverse_proxy 127.0.0.1:8025";

fn native_targets() -> NativeTargets<'static> {
    NativeTargets {
        phpinfo_dir: "/Users/me/fadogen/phpinfo",
        php_address: "127.0.0.1:9000",
    }
}

fn mailpit_block() -> String {
    generate_reverse_proxy_block("Mailpit email testing UI", "mail", 8025)
}

/// The body of the HTTPS block serving `host`, or `None` when none does.
/// Bounded to that one block: the shared services are rendered together,
/// so an unscoped search would accept a directive belonging to Mailpit.
fn https_block_for<'a>(blocks: &'a str, host: &str) -> Option<&'a str> {
    blocks
        .split_once(&format!("https://{host} {{"))?
        .1
        .split_once("\n}")
        .map(|(body, _)| body)
}

#[test]
fn the_reverb_block_serves_the_host_a_generated_project_addresses() {
    // A project generated with Reverb gets `REVERB_HOST=reverb.dev.localhost`
    // in its `.env`, and its browser opens the WebSocket on that name. Serve
    // anything else and the `*.dev.localhost` catch-all answers the 404 page
    // instead of the WebSocket server.
    let host = shared_service_host(REVERB_PROXY_SUBDOMAIN);
    let blocks = shared_service_blocks(Some(8080), None, None);

    let reverb = https_block_for(&blocks, &host)
        .unwrap_or_else(|| panic!("no block serves {host}: {blocks}"));
    assert!(
        reverb.contains("reverse_proxy 127.0.0.1:8080"),
        "the block must reach the running Reverb: {reverb}"
    );

    // Nothing is mounted for a Reverb that is not installed.
    let without = shared_service_blocks(None, None, None);
    assert!(
        https_block_for(&without, &host).is_none(),
        "an absent Reverb must leave the name unserved: {without}"
    );
}

#[test]
fn main_caddyfile_emits_paths_in_backticks_preserving_backslashes() {
    // Windows absolute paths contain backslashes, which Caddy treats as
    // escapes inside double quotes. The CA cert/key and phpinfo root must be
    // emitted in backtick tokens so the paths survive verbatim.
    let cert = r"C:\Users\me\AppData\fadogen\ca.pem";
    let key = r"C:\Users\me\AppData\fadogen\ca.key";
    let phpinfo = r"C:\Users\me\AppData\fadogen\phpinfo";
    let native = NativeTargets {
        phpinfo_dir: phpinfo,
        php_address: "127.0.0.1:9000",
    };
    let content = build_main_caddyfile_content(cert, key, &SERVER, &native, "", ADMIN_SOCKET);

    assert!(content.contains(&format!("cert `{cert}`")));
    assert!(content.contains(&format!("key `{key}`")));
    assert!(content.contains(&format!("root * `{phpinfo}`")));
    // The buggy double-quoted form must not appear.
    assert!(!content.contains(&format!("cert \"{cert}\"")));
}

#[test]
fn the_main_caddyfile_imports_projects_and_serves_phpinfo_through_fpm() {
    // The phpinfo block is always rendered: the default PHP-FPM runs
    // whatever the projects' modes are (ADR 0025).
    let content = build_main_caddyfile_content(
        CERT,
        KEY,
        &SERVER,
        &native_targets(),
        &mailpit_block(),
        ADMIN_SOCKET,
    );

    assert!(content.contains("import projects/*"));
    assert!(content.contains("https://phpinfo.dev.localhost {"));
    assert!(content.contains("php_fastcgi 127.0.0.1:9000"));
    assert!(content.contains(MAILPIT_BLOCK));
    assert!(content.contains("https://*.dev.localhost, https://localhost {"));
    assert!(content.contains("HTML 404"));
    assert!(content.contains(&format!("name \"{CA_NAME}\"")));
}

#[test]
fn every_local_https_host_is_also_announced_on_localhost() {
    // Safari never sends `localhost` to iCloud Private Relay, and sends
    // every other name there, where a local site cannot be reached.
    let shared = shared_service_blocks(Some(8080), Some(3900), Some(8108));
    let content =
        build_main_caddyfile_content(CERT, KEY, &SERVER, &native_targets(), &shared, ADMIN_SOCKET);

    let mut hosts = 0;
    for block in content.split("\nhttps://").skip(1) {
        let site = block.split("\n}\n").next().unwrap();
        assert!(
            site.contains("\n    header Alt-Svc `h3=\"localhost:443\"; ma=2592000; persist=1`\n"),
            "{site}"
        );
        hosts += 1;
    }
    // phpinfo, mail, reverb, s3, typesense and the fallback.
    assert_eq!(hosts, 6, "{content}");
}

#[test]
fn the_main_caddyfile_keeps_the_ca_the_shared_services_and_the_fallback() {
    // Whatever the projects run in, the Proxy local serves the CA, the
    // shared services (Mailpit on its published port), the project
    // imports and the fallback page (ADR 0002, ADR 0025).
    let content = build_main_caddyfile_content(
        CERT,
        KEY,
        &SERVER,
        &native_targets(),
        &mailpit_block(),
        ADMIN_SOCKET,
    );

    assert!(content.contains("import projects/*"));
    assert!(content.contains(&format!("cert `{CERT}`")));
    assert!(content.contains(&format!("name \"{CA_NAME}\"")));
    assert!(content.contains("https://mail.dev.localhost {"));
    assert!(content.contains(MAILPIT_BLOCK));
    assert!(content.contains("https://*.dev.localhost, https://localhost {"));
    assert!(content.contains("HTML 404"));
    assert!(content.contains("http://*.dev.localhost {"));
}

/// The admin socket of a macOS install: the data directory of the app
/// holds a space, which the token must keep.
const ADMIN_SOCKET: &str = "/Users/me/Library/Application Support/app.fadogen.dev/caddy/admin.sock";

/// The global options block of a rendered main Caddyfile.
fn global_block(content: &str) -> &str {
    content
        .split_once("\n{\n")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .map(|(body, _)| body)
        .unwrap_or_else(|| panic!("no global block: {content}"))
}

/// The bodies of the sites of a rendered Caddyfile, by their addresses.
fn sites(content: &str) -> Vec<(&str, &str)> {
    content
        .split("\nhttp")
        .skip(1)
        .map(|site| {
            let (addresses, rest) = site.split_once(" {\n").unwrap();
            (addresses, rest.split_once("\n}\n").unwrap().0)
        })
        .collect()
}

#[test]
fn every_site_answers_this_computer_only() {
    let shared = shared_service_blocks(Some(8080), Some(3900), Some(8108));
    let main =
        build_main_caddyfile_content(CERT, KEY, &SERVER, &native_targets(), &shared, ADMIN_SOCKET);
    let project = crate::domain::services::caddy::native_site_tests::project(Path::new("/p"));
    let targets = ProjectProxyTargets {
        default_php_version: "8.4".into(),
        reference_dir: Default::default(),
    };
    let own = site::project_caddyfile_content(&project, &targets)
        .unwrap()
        .unwrap();
    let tunnel =
        tunnel_caddyfile_content(&project, "shop.example.com", Some("hash"), "8.4").unwrap();

    // The filter comes ahead of `handle`, `redir` and every other directive.
    assert!(
        global_block(&main).contains("\n    order abort first"),
        "{main}"
    );
    // Six https sites and as many redirects but that of the fallback, whose
    // one block serves two names.
    assert_eq!(sites(&main).len(), 12, "{main}");
    for content in [&main, &own, &tunnel] {
        for (addresses, body) in sites(content) {
            assert!(
                body.starts_with(
                    "    @elsewhere not remote_ip 127.0.0.0/8 ::1\n    abort @elsewhere\n"
                ),
                "http{addresses}: {body}"
            );
        }
    }
}

#[test]
fn the_admin_api_listens_on_the_private_socket_only() {
    // A pod reaches a TCP port of the host through its gateway, and a
    // forged `Host` header passes the guard of Caddy (issue #313). The
    // admin API listens on a socket file only its owner can open, and on
    // no TCP address at all.
    let content = build_main_caddyfile_content(
        CERT,
        KEY,
        &SERVER,
        &native_targets(),
        &mailpit_block(),
        ADMIN_SOCKET,
    );

    let global = global_block(&content);
    assert!(
        global.contains(&format!("    admin `unix/{ADMIN_SOCKET}|0600`\n")),
        "the global block must carry the private socket: {global}"
    );
    assert_eq!(
        content
            .lines()
            .filter(|line| line.trim_start().starts_with("admin"))
            .count(),
        1,
        "no other admin address may be rendered: {content}"
    );
    assert!(!content.contains("2019"), "{content}");
}

#[test]
fn a_windows_socket_path_is_rendered_intact() {
    // Windows serves the admin API on an AF_UNIX socket too, issue #315.
    // Its path holds backslashes, which the backtick token keeps
    // verbatim, and the space of a user name.
    const WINDOWS_SOCKET: &str =
        r"C:\Users\Jane Doe\AppData\Roaming\app.fadogen.dev\caddy\admin.sock";
    let content = build_main_caddyfile_content(
        CERT,
        KEY,
        &SERVER,
        &native_targets(),
        &mailpit_block(),
        WINDOWS_SOCKET,
    );

    let global = global_block(&content);
    assert!(
        global.contains(&format!("    admin `unix/{WINDOWS_SOCKET}|0600`\n")),
        "the global block must carry the socket intact: {global}"
    );
    assert_eq!(
        content
            .lines()
            .filter(|line| line.trim_start().starts_with("admin"))
            .count(),
        1,
        "no other admin address may be rendered: {content}"
    );
    assert!(!content.contains("2019"), "{content}");
}
