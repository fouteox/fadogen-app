# Creating Laravel applications in Fadogen

Choose Laravel and the Laravel CLI generator for PHP, or choose Laravel Rust or Laravel Go. Select the destination and project name. With **Configure services with Fadogen** off, Fadogen passes the installer choices through unchanged. Turning it on applies the additional settings to the completed starter before publication. For example, Laravel Go can use SQLite, a Redis queue backed by Valkey and a scheduler in one project. Its entire installer command is still `laravel new demo --go`.

## Official baseline

The reference is [Laravel CLI 0.5.5](https://github.com/laravel/cli-releases/releases/tag/v0.5.5) and its `laravel new --help` output. The installer owns the starter version. The inspected projects use [Laravel PHP 13.x](https://github.com/laravel/laravel/tree/13.x/config), [Laravel Rust 0.4.0](https://github.com/laravel/rust-framework/tree/v0.4.0/docs) and [Laravel Go 0.4.0](https://pkg.go.dev/go.laravel.com@v0.4.0). See the [PHP](https://laravel.com/docs/13.x), [Rust](https://laravel.com/rust/docs) and [Go](https://laravel.com/go/docs) framework manuals.

| Choice               | PHP                                                                                          | Rust                     | Go                       |
| -------------------- | -------------------------------------------------------------------------------------------- | ------------------------ | ------------------------ |
| Language             | `--php`                                                                                      | `--rust`                 | `--go`                   |
| Database             | `--database` with sqlite, mysql, mariadb, pgsql or sqlsrv                                    | PostgreSQL starter       | PostgreSQL starter       |
| Starter              | Plain, `--react`, `--svelte`, `--vue`, `--livewire` or `--using vendor/package`              | Official Inertia starter | Official Inertia starter |
| Kit options          | `--livewire-class-components`, `--workos`, `--teams`, `--no-authentication` where applicable | Starter defaults         | Starter defaults         |
| Test runner          | `--pest` or `--phpunit`                                                                      | Cargo                    | Go                       |
| Assets and assistant | `--npm`, `--no-node`, `--boost`, `--no-boost`                                                | Starter defaults         | Starter defaults         |
| Replace destination  | `--force` or its alias `-f`, explicit selection only                                         | Refused by CLI           | Refused by CLI           |

CLI default omits the corresponding argument. PHP defaults observed with the test tools are a plain application with SQLite, Pest, npm and Boost. A PHP replacement is staged in a sibling directory and preserves the previous tree in a hidden backup. Changing the destination clears the replacement decision. The separate Fadogen PHP generator keeps its own starter, Volt, JS package manager and service choices.

## Optional settings

A default driver leaves the starter value untouched. In both compiled starters, cache, sessions and queue use the database, mail and broadcasting use logs, the local disk is selected and Inertia SSR is off. A compiled project with services enabled starts with a managed PostgreSQL selection. PHP uses its installer database choice.

| Setting        | All three                                                                       | PHP additions                                                 | Rust and Go additions                                           |
| -------------- | ------------------------------------------------------------------------------- | ------------------------------------------------------------- | --------------------------------------------------------------- |
| Database       | SQLite, MySQL, MariaDB, PostgreSQL                                              | External SQL Server                                           | Driver registration and rebuild                                 |
| Cache          | database, redis, failover                                                       | array, file, storage, memcached, dynamodb, octane             | memory, discard                                                 |
| Sessions       | database, redis, file, cookie                                                   | array, memcached, dynamodb                                    | memory                                                          |
| Queue          | database, redis, sync, sqs                                                      | beanstalkd, background, deferred, failover, Horizon for Redis | cloud, discard                                                  |
| Redis protocol | Redis or Valkey for any Redis driver                                            | Horizon prefix                                                | Named project queue                                             |
| Storage        | local, public, external S3 or a project bucket on Garage                        | Flysystem S3 adapter                                          | Rust S3 feature, Go built-in driver                             |
| Broadcast      | log, Reverb                                                                     | null                                                          | discard                                                         |
| Search         | database, Typesense, Meilisearch                                                | Scout with Algolia or collection                              | Turbopuffer, discard                                            |
| Mail           | log, Resend, SES, failover                                                      | Mailpit SMTP, array, Postmark, sendmail, roundrobin           | No built-in SMTP transport                                      |
| Scheduler      | `schedule:work` locally and `schedule:run` every minute in production           | `composer fadogen:schedule`                                   | Supervised `dev:schedule`                                       |
| Runtime        | Native and deployable container image                                           | PHP-FPM, FrankenPHP with Octane, managed Podman pod           | Laravel dev server, worker and Vite, optional Inertia SSR build |
| Delivery       | Containerfile, deployment guide, build, deployment, rollback and Renovate files | Octane command when selected                                  | Rust or Go executable and frontend assets                       |

### Local services and deployment

- SQLite creates no database service. Rust uses `storage/app/database.sqlite` and Go uses `storage/database.sqlite`. A server database uses the project's hostname with hyphens replaced by underscores and the selected local port. Rust changes the Cargo database feature and Go registers the driver in `bootstrap/app.go`. MySQL and MariaDB share a driver and retain distinct URL schemes. Both frameworks migrate with their own application executable.
- The [Native process supervisor](adr/0029-project-processes-in-the-native-mode.md) manages the compiled applications. Synchronous and discard queues need no worker. The managed PHP pod expects PHP services. Compiled projects use their own Containerfile for container deployment. The local proxy warning remains available for applications that need absolute HTTPS URLs.
- The local service plan uses the installed versions and ports. Redis and Valkey share the Redis protocol. Typesense indexes, project buckets and cache prefixes use the project name. Availability of native Valkey, Typesense and Garage builds varies by platform. Native Horizon requires pcntl. Octane and the PHP pod require a supported FrankenPHP image. The Octane cache store also requires an Octane server with a compatible cache implementation.
- External drivers need their provider configuration, including credentials, tables, queues, buckets or indexes. SQL Server and Memcached require their PHP extensions. Garage supplies local AWS settings. If using another AWS service, provide separate credentials through the application's provider configuration. Cloud queues need the Laravel Cloud agent. Fadogen never creates external accounts.
- Supply production secrets and endpoints at deployment. The image includes driver choices. Run the migrations and any workers described in `DEPLOYMENT.md`. A server-rendered frontend needs a Node companion for `bootstrap/ssr/app.js`. Set the public Reverb variables before building assets. The development environment and local database stay outside Git and the build context.

## Verification

The [parity workflow](../.github/workflows/laravel-cli.yml) generates fresh applications directly with the official executable and through Fadogen, compares the starter files, then configures the generated application. It runs migrations, checks scheduling, clears the cache and exercises a worker against isolated SQL and Redis instances. The PHP matrix invokes the real installer for 10,368 combinations using recording stand-ins for Composer, PHP and npm to inspect its decisions without downloading 10,368 projects. A separate test checks the published flags and the rejection of PHP-only flags by both other languages.

Run `vp exec bun test` for the mounted form and service matrix. From `src-tauri`, run `cargo test --locked --lib generation::laravel_cli` for the offline request, driver and delivery tests. The hosted comparison uses disposable Linux runners. It does not send mail, publish to a live deployment or contact paid providers.
