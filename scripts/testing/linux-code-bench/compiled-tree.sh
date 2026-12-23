#!/bin/bash
# Usage: compiled-tree.sh <go|rust> <name>. Creates ~/Sites/<name> from the
# official Laravel starter at a pinned commit, with its front built and the
# routes the bench reads the project through: a row in PostgreSQL, a list in
# Redis and a marker the bench edits, compiled into the server.
set -eu
language=$1; name=$2
tree=$HOME/Sites/$name
case $language in
  go) commit=c849ba1bbb40510e741e1e896210f492895a72f8 ;;
  rust) commit=2b825621c61a6118256dcc3186a084f18ef2da4b ;;
  *) echo "unknown language: $language" >&2; exit 2 ;;
esac
# A download fails now and then: three attempts, as for the Laravel tree.
retry() { for pause in 15 45; do if "$@"; then return 0; fi; sleep "$pause"; done; "$@"; }
rm -rf "$tree"
git init -q "$tree"
cd "$tree"
retry git fetch -q --depth 1 "https://github.com/laravel/$language" "$commit"
git checkout -q FETCH_HEAD
# Without its manifest the home page has no script to load.
retry podman run --rm --user 0:0 --security-opt label=disable -v "$tree:$tree" -w "$tree" \
  docker.io/library/node:24-trixie-slim sh -c 'npm ci --no-audit --no-fund && npm run build'

if [ "$language" = go ]; then
  cat >routes/api.go <<'GO'
package routes

import (
	laravel "go.laravel.com"
	"go.laravel.com/config"
	"go.laravel.com/db"
	"go.laravel.com/redis"
	"go.laravel.com/routing"
	"go.laravel.com/web"
)

const benchMarker = "before"

func API(route *routing.Router, cfg *config.Config) {
	route.Get("/version", version)
	route.Get("/bench/read", benchRead)
	route.Get("/bench/write/{label}", benchWrite)
}

func version(*web.Request) *web.Response {
	return web.JSON(map[string]string{"laravel": laravel.Version})
}

func benchRead(r *web.Request) *web.Response {
	rows, err := db.Select[string](r, "select label from bench_rows order by id")
	if err != nil {
		return web.Fail(err)
	}
	labels, err := redis.From(r).LRange(r, "bench-labels", 0, -1).Result()
	if err != nil {
		return web.Fail(err)
	}
	return web.JSON(map[string]any{"rows": rows, "redis": labels, "marker": benchMarker})
}

func benchWrite(r *web.Request) *web.Response {
	label := r.PathValue("label")
	if _, err := db.Exec(r, "insert into bench_rows (label) values (?)", label); err != nil {
		return web.Fail(err)
	}
	if err := redis.From(r).RPush(r, "bench-labels", label).Err(); err != nil {
		return web.Fail(err)
	}
	return benchRead(r)
}
GO
else
  cat >src/routes/api.rs <<'RUST'
use laravel::prelude::*;
use laravel::{db, redis};
use serde_json::{Value, json};

const BENCH_MARKER: &str = "before";

pub fn routes(route: &mut Router) {
    route.get("/version", async || Json(json!({ "laravel": laravel::VERSION })));
    route.get("/bench/read", bench_read);
    route.get("/bench/write/{label}", bench_write);
}

async fn bench_read() -> laravel::Result<Json<Value>> {
    let rows = db::query!("SELECT label FROM bench_rows ORDER BY id")
        .select_as::<String>()
        .await?;
    let labels = redis::lrange("bench-labels", 0, -1).await?;
    Ok(Json(json!({ "rows": rows, "redis": labels, "marker": BENCH_MARKER })))
}

async fn bench_write(Params(label): Params<String>) -> laravel::Result<Json<Value>> {
    db::query!("INSERT INTO bench_rows (label) VALUES ({label})")
        .insert()
        .await?;
    redis::rpush("bench-labels", &label).await?;
    bench_read().await
}
RUST
fi
