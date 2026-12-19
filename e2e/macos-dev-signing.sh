#!/bin/bash
# Exercise the Tauri development launcher on a disposable macOS runner. Two
# different executables must read the same item with prompts forbidden.
set -euo pipefail

[[ "${FADOGEN_DISPOSABLE_E2E:-}" == 1 && "${RUNNER_OS:-}" == macOS ]]
keychain="$RUNNER_TEMP/e2e.keychain-db"
[[ -f "$keychain" ]]
tmp=$(mktemp -d "$RUNNER_TEMP/fadogen signing.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
umask 077

# The test identity exists only in this throwaway runner's E2E keychain.
# No production certificate, signing secret or change to root trust is needed.
export TEST_PASSWORD
TEST_PASSWORD=$(openssl rand -hex 24)
openssl req -new -x509 -newkey rsa:2048 -days 1 -subj '/CN=Fadogen signing test' \
  -addext 'basicConstraints=critical,CA:FALSE' -addext 'extendedKeyUsage=critical,codeSigning' \
  -addext 'keyUsage=critical,digitalSignature' -passout env:TEST_PASSWORD \
  -keyout "$tmp/test.key" -out "$tmp/test.crt"
openssl pkcs12 -export -in "$tmp/test.crt" -inkey "$tmp/test.key" \
  -passin env:TEST_PASSWORD -passout env:TEST_PASSWORD -out "$tmp/test.p12" \
  -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1
security import "$tmp/test.p12" -P "$TEST_PASSWORD" -T /usr/bin/codesign -k "$keychain"
unset TEST_PASSWORD
security set-key-partition-list -S apple-tool:,apple: -k e2e "$keychain"
fingerprint=$(openssl x509 -in "$tmp/test.crt" -noout -fingerprint -sha1 | cut -d= -f2 | tr -d :)

# Use the actual project command and platform override with a tiny executable.
# A space in the path and argument also checks Cargo's argument boundaries.
ln -s "$PWD/node_modules" "$tmp/node_modules"
ln -s "$PWD/scripts" "$tmp/scripts"
cp package.json "$tmp/"
mkdir -p "$tmp/src-tauri/src"
cp src-tauri/tauri.macos.conf.json "$tmp/src-tauri/"
cd "$tmp"
cat >src-tauri/tauri.conf.json <<'JSON'
{"identifier":"app.fadogen.signing.fixture","version":"0.1.0"}
JSON
cat >src-tauri/Cargo.toml <<'TOML'
[package]
name = "fadogen"
version = "0.1.0"
edition = "2024"

[dependencies]
security-framework = "=3.7.0"
TOML
cat >src-tauri/src/main.rs <<'RUST'
use security_framework::os::macos::keychain::SecKeychain;

fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("test argument"));
    let _no_ui = SecKeychain::disable_user_interaction().unwrap();
    let keychain = SecKeychain::default().unwrap();
    let service = "app.fadogen.signing.fixture";
    match include_str!("step") {
        "write" => keychain.set_generic_password(service, "probe", b"fixture").unwrap(),
        "read" => {
            let (password, _) = keychain.find_generic_password(service, "probe").unwrap();
            assert_eq!(password.as_ref(), b"fixture");
        }
        _ => panic!("unexpected step"),
    }
    std::fs::write("executed", include_str!("step")).unwrap();
}
RUST

run_fixture() {
  vp run tauri dev --no-watch --no-dev-server -- -- "test argument"
}

printf write >src-tauri/src/step
if FADOGEN_DEV_SIGNING_IDENTITY=- run_fixture || [[ -f src-tauri/executed ]]; then
  echo 'An invalid identity launched the app' >&2
  exit 1
fi

export FADOGEN_DEV_SIGNING_IDENTITY="$fingerprint"
app=src-tauri/target/debug/fadogen
run_fixture
[[ "$(cat src-tauri/executed)" == write ]]
codesign --verify --strict "$app"
codesign -d -r- "$app" 2>&1 | grep '^designated => ' >"$tmp/first"
grep -Fq 'identifier "app.fadogen.app.dev"' "$tmp/first"
before=$(shasum -a 256 "$app")
printf read >src-tauri/src/step
run_fixture
[[ "$(cat src-tauri/executed)" == read && "$before" != "$(shasum -a 256 "$app")" ]]
codesign --verify --strict "$app"
codesign -d -r- "$app" 2>&1 | grep '^designated => ' >"$tmp/second"
diff "$tmp/first" "$tmp/second"
