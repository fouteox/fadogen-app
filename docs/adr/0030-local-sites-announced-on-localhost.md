# Local sites announced on localhost

Safari sends every host name to iCloud Private Relay, except the exact name `localhost`, IP literals and `*.local`. The relay cannot reach a site of the user's own machine. For a page on `*.dev.localhost`, Safari then shows "This Connection Is Not Private" before the first byte reaches the Proxy local, and a page that did open may fail to load its scripts and styles from Vite on another port. Measured on macOS 27.3 with Safari 27.3 and Private Relay on. The names of the other reserved domains, `.test`, `.internal` and `.home.arpa`, behave the same.

The sites keep their names, and Safari is told that `localhost` serves them too:

- **The Proxy local answers every local HTTPS host with `Alt-Svc: h3="localhost:443"; ma=2592000; persist=1`** (RFC 7838). Once a site has answered, Safari connects to `localhost` over HTTP/3 for it. The relay is not asked, and the URL, the certificate, the cookies and the origin remain those of the site. Caddy already listens for HTTP/3 on port 443 and announces `:443`, which names the site itself and goes back to the relay. The header is set before the site answers, so an error page carries it too and never brings back the default.
- **The Proxy local serves `localhost` with the server certificate of the app.** Safari asks for the certificate of `localhost` when it follows the announcement, and the standard requires that certificate to cover the site too. Caddy issues one certificate per name, and without one for `localhost` the handshake fails and Safari goes back to the relay. The certificate covers `*.dev.localhost`, `dev.localhost` and `localhost`. The app issues it again under the same authority when it lacks a name or expires within 30 days, since every site now depends on it.
- **Vite of a Laravel project is published on `https://localhost:<port>`.** `server.hmr.host` is the option `laravel-vite-plugin` reads for it, and Laravel documents it. Fadogen writes it into the `vite.config` of a PHP project it generates, since the developer starts Vite there. For a Laravel Rust or Laravel Go project the app starts Vite, so it passes `--config` with a file of its own, `vite.localhost.mjs`. That file loads the config of the project and adds the host, and the files of the project stay untouched (ADR 0029). A host the project names itself wins. A `dev:vite` script that is more than one plain Vite command, or that names a config or a folder, starts as it is. The starters of December 2026 publish `localhost` without this file, but only because Vite 8.3 loses `server.hmr` when another plugin adds `server` options, which leaves the `server.host` of the starter. A project without that option, or a Vite without that defect, publishes the host of `APP_URL`.

A tunnel never announces `localhost`: a visitor would look for the site on their own machine.

## What remains

Safari stores an alternative per site, so the header cannot act before a first answer. The first visit of a project still shows the notice once, with its button to continue. The header announces the alternative for 30 days, and every answer carries it again. No setting of macOS or Safari is changed or asked for.

## Rejected

- **`APP_URL=https://localhost` for the Vite process**: the plugin reads its host there, but so does the project. `VITE_APP_URL="${APP_URL}"` would give the browser `https://localhost` instead of the URL of the site.
- **`*.local`**: never relayed, but the name belongs to multicast DNS. When the app is closed, another machine of the network may answer for it.
- **A page on `localhost` whose link opens the site**: Safari 27.3 then preconnects without the relay and shows no notice at all. WebKit treats these direct preconnects as a leak and is closing them, https://github.com/WebKit/WebKit/pull/78557 among others.
- **`https://localhost:<port>` for the sites themselves**: cookies ignore the port, so the projects would share their sessions.
- **Vite behind the Proxy local**: the HMR would cross it, against ADR 0018, for what `localhost` already gives.
