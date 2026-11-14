# Local database reconciliation

A project's database volume outlives its Unit and its `.env`. MariaDB, MySQL
and PostgreSQL image variables initialize a fresh data directory; they do not
rotate an existing account. After a successful project gesture, Fadogen observes
the database member and reconciles a changed database name, user, password or
port only when that member is active. Mode switches, project switches and
startup use the same completion boundary. An OFF project keeps its previous
receipt until a later active start. Failed SQL keeps the work pending and is
reported under that project's reconciliation scope. Recreating the Machine
invalidates runtime receipts, including those of OFF projects, while retaining
the administrator credentials.

A random administrator credential is generated once per exact catalog volume
name (project slug, persistent key and engine), atomically persisted under the host reference directory's `.database/`
subdirectory. Credentials and reconciliation receipts are private (0600 files,
0700 directory). They survive removal of the Unit family, as volumes do. The
credential and its directory entry are synced before initialization. Application
credentials never replace the administrator credential. Unit reference copies,
applied markers and newly deposited remote Units are also private.

MariaDB/MySQL keep the administrator at `root@localhost` over the Unix socket.
`--skip-name-resolve` separates the application account at numeric loopback
`127.0.0.1`, including when its name is `root`. PostgreSQL bootstraps a reserved
`_fadogen_admin` superuser; application logins inherit the `_fadogen_owner` NOLOGIN
role and start sessions as that role. Database and migration-object ownership
thus survives changing the login. Both role names are reserved for Fadogen.
PostgreSQL's local socket uses trust for administrative exec; TCP uses SCRAM,
except an explicitly passwordless application login receives a narrowly scoped
loopback trust entry. Changing it to a nonempty password removes that entry.
The HBA file is generated with explicit rule ordering using raw psql output
(COPY TEXT would escape backslashes incorrectly), synced and atomically replaced
before reloading PostgreSQL, in the file the server itself names: an image's
data directory is not its mount point, PostgreSQL 18 keeping its data under
/var/lib/postgresql/18/docker while mounting /var/lib/postgresql. A server
that names no rules file stops the reconciliation under its own code.
Control characters in identity names are refused before any SQL.
Administrative sessions pin search_path to pg_catalog.

The SQL uses CREATE, ALTER and GRANT, never DROP. Old databases and accounts
remain; when the same username changes password, the old password stops working.
Migrations and seeders remain the developer's gesture. SQL and credentials go
through `PodmanPort::exec_script`, as variables of a script read on stdin rather
than SSH arguments.
The script waits for the final server's TCP listener (the temporary bootstrap
server disables networking), executes through the administrative socket, then
requires a TCP connection as the application's desired login. For a nonempty
password, a deliberately different password must also be refused before the
receipt advances, including while PostgreSQL is reloading its HBA rules.
Client stderr is not propagated because SQL errors can echo credentials.
PostgreSQL receives the database name through PGDATABASE, so names containing
`=` or URI prefixes remain literal and cannot override the pinned connection.

This is the schema for this unreleased app, not a compatibility migration for
volumes initialized by earlier builds with unknown random root passwords.
The administrator credential is local state and must be retained with the
project volume; deleting it is not a reset-data operation.

## Upstream evidence

Checked against the official entrypoint sources on 2026-09-07:

- [MariaDB entrypoint](https://github.com/MariaDB/mariadb-docker/blob/master/docker-entrypoint.sh)
  calls `mariadb-install-db --auth-root-authentication-method=normal`. The
  generic MariaDB default `unix_socket` documentation does **not** describe
  this image's root account. Root authentication therefore uses the managed
  password, not an assumed passwordless socket login.
- [MySQL 8.4 entrypoint](https://github.com/docker-library/mysql/blob/master/8.4/docker-entrypoint.sh)
  initializes only when the data directory is empty. Fadogen supplies a stable
  root password and `MYSQL_ROOT_HOST=localhost`, never a random password that
  is printed once and then lost to the application.
- [PostgreSQL 17 entrypoint](https://github.com/docker-library/postgres/blob/master/17/bookworm/docker-entrypoint.sh)
  uses `POSTGRES_USER` for the initial superuser. Fadogen explicitly configures
  local trust and host SCRAM instead of relying on initdb defaults.
- [libpq connection parameters](https://www.postgresql.org/docs/17/libpq-connect.html)
  expands an explicitly supplied dbname as conninfo before applying environment
  defaults; PGDATABASE avoids that expansion for a literal database name.
- [PostgreSQL SET ROLE](https://www.postgresql.org/docs/17/sql-set-role.html)
  documents connection-time role settings; [HBA rules](https://www.postgresql.org/docs/17/auth-pg-hba-conf.html)
  are evaluated in order, with quoted user names treated literally.

The CI image qualification is the executable check against the exact catalog
pins, at the highest major each engine pins: MariaDB 12.3.3, MySQL 9.7.2 and
PostgreSQL 18.6 on 2026-09-17. Source inspection alone does not qualify their
runtime behavior.

## Validation

Regular `cargo test --workspace --locked` covers deferred OFF work, retries,
scoped errors, secret transport, private persistence and SQL quoting. The CI
Rust job additionally runs the ignored image test on its disposable Linux
runner, with Podman installed. It publishes no ports and removes only its
uniquely named test containers and their anonymous volumes:

```sh
FADOGEN_DISPOSABLE_DATABASE_TESTS=1 cargo test --locked --lib \
  pinned_images_reconcile_credentials_without_losing_data -- --ignored --nocapture
```

Only run that command on a disposable qualification host, never against the
user's development infrastructure. It verifies all three images with real
volume restarts, creation and alteration of migration tables after a username
change, preservation of old data and accounts, database and password changes,
passwordless root login and later rotation, plus deliberately wrong passwords
over TCP. The Linux OCI test does not qualify the macOS Machine/systemd or
arm64 image paths; unit tests cover transport and orchestration separately.

The same runner loads a Laravel schema dump into the pinned images (issue
#153):

```sh
FADOGEN_DISPOSABLE_DATABASE_TESTS=1 cargo test --locked --lib \
  pinned_images_load_a_laravel_schema_dump_as_the_project -- --ignored --nocapture
```

It writes the dump with the commands of Laravel 12.58's `schema:dump`, loads it
into an empty database under the project's login, checks that the login writes
to the loaded tables and that PostgreSQL gives them to the owner role, that a
database with a table is never loaded again, and that a dump breaking halfway
leaves no table behind.
