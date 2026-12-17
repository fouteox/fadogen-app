"""Install only on disposable hosted runners and check an isolated data directory."""
import hashlib
import os
from pathlib import Path
import plistlib
import sqlite3
import subprocess as sp
import time
import uuid

assert os.environ.get("GITHUB_ACTIONS") == "true"
assert os.environ.get("QA_RUNNER") == "github-hosted"
assert os.environ["GITHUB_REPOSITORY"] == "fouteox/fadogen-app"
assert os.environ["GITHUB_REF"] == "refs/heads/codex/recette-installateurs-674"
runner = os.environ["RUNNER_OS"]
scratch = Path(os.environ["RUNNER_TEMP"]) / "fadogen-install-check"
scratch.mkdir()
identifier = "app.fadogen.qa674"
home = Path.home()
if runner == "Windows":
    root = Path(os.environ["LOCALAPPDATA"])
    package_dir, suffix = "nsis", "exe"
elif runner == "macOS":
    root = home / "Library/Application Support"
    package_dir, suffix = "dmg", "dmg"
else:
    root = Path(os.getenv("XDG_DATA_HOME", home / ".local/share"))
    package_dir, suffix = "deb", "deb"
profile = root / identifier
assert not profile.exists(), "QA profile must start empty"
db = profile / "data/fadogen.db"
artifacts = list((Path("src-tauri/target/release/bundle") / package_dir).glob("*." + suffix))
assert len(artifacts) == 1, artifacts
package = artifacts[0].resolve()
with package.open("rb") as f:
    digest = hashlib.sha256(f.read()).hexdigest()
print("PACKAGE", package.name, package.stat().st_size, digest, flush=True)

if runner == "Linux":
    name = sp.check_output(["dpkg-deb", "-f", package, "Package"], text=True).strip()
    assert "fadogen" in name.lower() and "qa" in name.lower(), name
    exe = Path("/usr/bin/fadogen-qa")
    def install():
        sp.run(["sudo", "dpkg", "-i", package], check=True, timeout=180)
    def uninstall():
        sp.run(["sudo", "dpkg", "--remove", name], check=True, timeout=120)
elif runner == "macOS":
    apps = scratch / "Applications"
    apps.mkdir()
    dest = apps / "FadogenQA.app"
    exe = dest / "Contents/MacOS/fadogen-qa"
    def install():
        mount = scratch / "disk"
        sp.run(["hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, package], check=True, timeout=120)
        try:
            sp.run(["ditto", mount / dest.name, dest], check=True, timeout=180)
        finally:
            sp.run(["hdiutil", "detach", mount], check=True, timeout=90)
        with (dest / "Contents/Info.plist").open("rb") as f:
            assert plistlib.load(f)["CFBundleIdentifier"] == identifier
        sp.run(["codesign", "--verify", "--verbose", dest], check=True)
    def uninstall():
        dest.rename(scratch / ("removed-" + uuid.uuid4().hex + ".app"))
else:
    dest = scratch / "Installed"
    exe = dest / "fadogen-qa.exe"
    def install():
        sp.run([package,"/S","/D=" + str(dest)], check=True, timeout=240)
    def uninstall():
        uninstaller = next(dest.glob("uninstall*.exe"))
        sp.run([uninstaller,"/S"], check=True, timeout=180)
        for _ in range(120):
            if not exe.exists():
                break
            time.sleep(1)

marker = "QA-" + uuid.uuid4().hex
def check_data(seed=False):
    assert db.is_file()
    with sqlite3.connect(db.as_uri() + "?mode=rw", uri=True, timeout=20) as c:
        assert c.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        assert not c.execute("PRAGMA foreign_key_check").fetchall()
        assert c.execute("SELECT COUNT(*) FROM recovery_journal").fetchone() == (0,)
        if seed:
            c.execute("UPDATE settings SET user_name = ? WHERE id = 1", (marker,))
        assert c.execute("SELECT user_name FROM settings WHERE id=1").fetchone() == (marker,)
    c.close()

def launch():
    assert exe.is_file(), exe
    proc = sp.Popen([exe], cwd=scratch)
    try:
        for i in range(90):
            if proc.poll() is not None:
                raise RuntimeError(f"Installed process stopped early with {proc.returncode}")
            if db.exists():
                try:
                    c = sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)
                    ready = c.execute("SELECT count(*) FROM recovery_journal").fetchone() == (0,)
                    c.close()
                    if ready:
                        time.sleep(8)
                        assert proc.poll() is None
                        return
                except sqlite3.Error:
                    pass
            time.sleep(1)
        raise RuntimeError(f"Profile was not initialized in {profile}")
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=12)
            except sp.TimeoutExpired:
                proc.kill()
                proc.wait()

assert not exe.exists()
install()
launch()
check_data(seed=True)
print("QA first launch and SQLite integrity OK", flush=True)
uninstall()
assert not exe.exists()
check_data()
print("QA uninstall preserved the profile OK", flush=True)
install()
launch()
check_data()
print("QA reinstall and second launch preserved the profile OK", flush=True)
uninstall()
assert not exe.exists()
check_data()
print("QA second uninstall and integrity OK", flush=True)

out = Path("qa-output")
out.mkdir()
dest_file = out / (package.name + ".cms")
sp.run(["openssl", "smime", "-encrypt", "-binary", "-aes256", "-outform", "DER", "-in", package, "-out", dest_file, ".github/package-qa/recipient.pem"], check=True, timeout=180)
assert dest_file.stat().st_size > package.stat().st_size
(out / "SHA256SUMS").write_text(f"{digest}  {package.name}\n")
