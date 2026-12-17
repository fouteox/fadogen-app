"""Serve only a synthetic row through the generated Laravel and verify it locally first."""
import os,subprocess,sqlite3,time,urllib.request,socket
from pathlib import Path
root=Path("src-tauri/.fixtures/qa-project").resolve()
assert os.environ["GITHUB_REF"] == "refs/heads/codex/recette-laravel-674"
os.chdir(root)
marker=os.environ["QA_MARKER"]
with sqlite3.connect("file:database/database.sqlite?mode=rw",uri=True) as db:
    assert db.execute("SELECT COUNT(*) FROM migrations").fetchone()[0]>0
    db.execute("CREATE TABLE qa_witness (value TEXT NOT NULL)")
    db.execute("INSERT INTO qa_witness VALUES (?)",(marker,))
db.close()
Path('routes/web.php').write_text("""<?php
use Illuminate\\Support\\Facades\\Route;
use Illuminate\\Support\\Facades\\DB;
Route::get('/', function () {
    abort_unless(DB::table('migrations')->count() > 0, 503);
    return response(DB::table('qa_witness')->value('value'), 200)
        ->header('Content-Type', 'text/plain');
});
""")
env=Path('.env')
values=[x for x in env.read_text().splitlines() if x.startswith('APP_KEY=')]
assert len(values)==1 and values[0].startswith('APP_KEY=base64:')
env.write_text(values[0]+"""
APP_ENV=testing
APP_DEBUG=false
APP_URL=https://retained.example.com
SESSION_DRIVER=array
CACHE_STORE=array
DB_CONNECTION=sqlite
LOG_CHANNEL=stderr
""")
Path('php-qa').chmod(0o755)
Path('Containerfile').write_text("""FROM docker.io/library/debian:trixie-slim
WORKDIR /app
COPY . /app/
CMD ["./php-qa", "-S", "0.0.0.0:80", "-t", "public"]
""")
with socket.socket() as sock:
    sock.bind(("127.0.0.1",0))
    port=sock.getsockname()[1]
proc=subprocess.Popen(["./php-qa","-S",f"127.0.0.1:{port}","-t","public"])
try:
    for _ in range(80):
        if proc.poll() is not None:raise RuntimeError('PHP exited')
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/",timeout=8) as response:
                assert response.read().decode().strip()==marker
                break
        except urllib.error.HTTPError:raise
        except urllib.error.URLError:time.sleep(.15)
    else:raise RuntimeError('PHP did not start')
finally:
    proc.terminate()
    proc.wait(timeout=10)
print('QA Laravel local native request and SQLite row OK')
subprocess.run(['tar','-czf','../qa.tar.gz','--exclude=.git','--exclude=.dockerignore','--exclude=.containerignore','--exclude=storage/logs/*.log','.'],check=True)
