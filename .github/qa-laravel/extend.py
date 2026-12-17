"""Extend two test fixtures on a disposable runner. No production source changes."""
from pathlib import Path
import os

assert os.environ["GITHUB_REF"] == "refs/heads/codex/recette-laravel-674"
gen = Path("src-tauri/src/domain/projects/generation/steps/real_generation_tests.rs")
deploy = Path("src-tauri/src/domain/servers/deployment/integration_tests/deployment.rs")
driver = Path("scripts/testing/qualify-deployment-vm.py")

def insert(path, anchor, code):
    content = path.read_text()
    assert content.count(anchor) == 1
    path.write_text(content.replace(anchor, code + anchor))

insert(gen, '    // The scaffold left with the arguments', '''
    let dest = fixture_cache().join("qa-project");
    assert!(!dest.exists());
    assert!(std::process::Command::new("cp").arg("-a").arg(&project).arg(&dest).status().unwrap().success());
    std::fs::copy(&pipeline.tooling.php_cli, dest.join("php-qa")).unwrap();
''')

insert(deploy, '    checked(&ssh, "export XDG_RUNTIME_DIR=', '''
    let domain = &retained.configuration.domain;
    let marker = std::env::var("QA_MARKER").unwrap();
    let target = image('d');
    let advance = service::deploy(&db, &server, &retained.request(), &target).await.unwrap();
    assert_eq!(advance.active, "green");
    assert_eq!(wait_https(&client, domain).await.trim(), marker);
    eprintln!("QA Laravel HTTPS and migrated SQLite row OK");
    assert_eq!(service::rollback(&db, &server, &retained.id).await.unwrap().image, image('a'));
    assert!(wait_https(&client, domain).await.contains("Hostname:"));
    eprintln!("QA Laravel rollback OK");
    service::deploy(&db, &server, &retained.request(), &target).await.unwrap();
    assert_eq!(wait_https(&client, domain).await.trim(), marker);
    eprintln!("QA Laravel redeployment OK");
''')
insert(driver, "            run('scp', *options, target + ':qualification/root.pem'", '''
            print('QA moving generated project into the isolated VM', flush=True)
            run('scp', *options, str(REPO / 'src-tauri/.fixtures/qa.tar.gz'), target + ':qualification/')
            deploy('mkdir qualification/qa && cd qualification/qa && tar -xzf ../qa.tar.gz && '
                   'podman build -t localhost/laravel-qa . && '
                   'podman run --rm localhost/laravel-qa ./php-qa artisan migrate:status --no-ansi && '
                   'podman push --tls-verify=false localhost/laravel-qa 127.0.0.1:5000/qualification/app:' + 'd' * 40)
''')
s = driver.read_text().replace("'Hostname:' in result.stdout", "result.stdout.strip() == os.environ['QA_MARKER']")
assert "result.stdout.strip()" in s
driver.write_text(s)
