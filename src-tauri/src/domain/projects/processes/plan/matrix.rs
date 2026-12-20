use super::*;
use std::fs;

const COMPILED: [ProjectServer; 2] = [ProjectServer::LaravelRust, ProjectServer::LaravelGo];

#[test]
fn compiled_starters_follow_current_settings_without_losing_their_server() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut cases = 0;
    for kind in COMPILED {
        for manager in ["npm", "yarn", "pnpm", "bun"] {
            for scheduler in [false, true] {
                for explicit in [false, true] {
                    let mut pkg = serde_json::json!({
                        "packageManager": format!("{manager}@1.0.0"),
                        "scripts": {
                            "dev": "concurrently npm:dev:*",
                            "dev:queue": "worker",
                            "dev:vite": "vp dev"
                        }
                    });
                    if explicit {
                        pkg["scripts"]["dev:server"] = "watch".into();
                    }
                    if scheduler {
                        pkg["scripts"]["dev:schedule"] = "schedule".into();
                    }
                    fs::write(root.join("package.json"), pkg.to_string()).unwrap();
                    for driver in ["sync", "discard", "database", "redis", "sqs", "cloud"] {
                        fs::write(
                            root.join(".env"),
                            format!("QUEUE_CONNECTION=redis\r\nexport QUEUE_CONNECTION=\"{driver}\" # selected\r\n")).unwrap();
                        for manual in [false, true] {
                            let commands = if manual {
                                vec![("jobs".into(), format!("{manager} run dev:queue"))]
                            } else {
                                vec![]
                            };
                            let stack = native(root, kind, &commands, None).unwrap();
                            assert!(stack.processes[0].server);
                            assert_eq!(stack.processes.iter().filter(|p| p.server).count(), 1);
                            assert_eq!(stack.install, Some(manager));
                            let has = |name| stack.processes.iter().any(|p| p.name == name);
                            assert_eq!(
                                has("dev:queue"),
                                !manual && !matches!(driver, "sync" | "discard")
                            );
                            assert_eq!(has("dev:schedule"), scheduler);
                            assert!(has("dev:vite"));
                            for process in stack.processes {
                                if let Command::Script(owner, script) = process.command {
                                    assert_eq!(owner, manager);
                                    assert_ne!(script, "dev");
                                } else {
                                    assert!(process.server && !explicit);
                                    assert_eq!(
                                        process.command == Command::GoRun,
                                        kind == ProjectServer::LaravelGo
                                    );
                                }
                            }
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 384);
}

#[test]
fn native_installation_depends_on_the_requested_script_and_package_manager() {
    for kind in COMPILED {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
        fs::write(root.join("yarn.lock"), "").unwrap();
        assert_eq!(
            native(root, kind, &[], Some("dev:server")).unwrap().install,
            None
        );
        assert!(native(root, kind, &[], Some("dev:missing")).is_err());
        assert_eq!(native(root, kind, &[], None).unwrap().install, Some("yarn"));
        fs::write(root.join(".pnp.cjs"), "").unwrap();
        assert_eq!(native(root, kind, &[], None).unwrap().install, None);
        fs::write(root.join("bun.lock"), "").unwrap();
        assert!(native(root, kind, &[], None).is_err());
        assert!(native(root, kind, &[], Some("dev:server")).is_ok());
    }
}

#[test]
fn a_dev_alias_must_not_launch_an_aggregate_or_one_shot_vite_command() {
    for kind in COMPILED {
        for body in [
            "vite & php artisan serve",
            "vite && echo ok",
            "vite --help",
            "vite --version",
            "vite -v",
            "vp dev --help",
            "vite preview",
        ] {
            let manifest = serde_json::json!({"scripts":{"dev":body}}).to_string();
            assert_eq!(plan(kind, Some(&manifest)).unwrap().len(), 1, "{body}");
        }
    }
}
