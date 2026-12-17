# Laravel Vite over local HTTPS

Generated Laravel projects use the existing Laravel Vite plugin with Fadogen's
wildcard server certificate. Fadogen writes `VITE_DEV_SERVER_CERT` and
`VITE_DEV_SERVER_KEY` into the project's ignored `.env`, and `hmr: { host: 'localhost' }`
into the `server` options of its `vite.config`. The page stays on the hostname of
`APP_URL` and loads its assets from `https://localhost:<port>`, the only name Safari
never sends to iCloud Private Relay (ADR 0030). The certificate contents and the
CA private key are never copied into the project. Machine-specific paths are
blanked when generating `.env.example`.

The plugin configures HTTPS, the listening hostname and the application's CORS
origin. React, Vue and Livewire keep their own plugins, `refresh: true`
configuration and server options. A configuration that already sets `hmr` is kept. Custom kits without `laravel-vite-plugin` are left untouched.
Vite and its watcher run natively in both local modes. The browser connects
directly to Vite's HTTPS port; the Proxy local continues serving the application
on port 443. No polling, container watcher or Vite reverse proxy is introduced.

## Existing projects

For an existing Laravel project on macOS, use its actual Fadogen hostname and the
following values in `.env` (replace the username):

```dotenv
APP_URL=https://my-project.dev.localhost
VITE_DEV_SERVER_CERT='/Users/your-user/Library/Application Support/app.fadogen.dev/pki/server.crt'
VITE_DEV_SERVER_KEY='/Users/your-user/Library/Application Support/app.fadogen.dev/pki/server.key'
```

Set the host in the `server` options of `vite.config.ts` or `vite.config.js`:

```js
server: {
    hmr: { host: 'localhost' },
},
```

Fadogen's PKI setup must have created the certificates and established trust first.
Start or restart the project's usual Vite command yourself after changing the
environment. Use the same installed app's certificate; do not reference `root.key`.
Do not commit your absolute paths into `.env.example`.

Explicit `server.host`, `server.hmr` or `server.https` settings override the plugin's
environment-derived defaults. A developer who serves the same project
with Herd or Valet has a certificate that does not cover `localhost`, and overrides the
host there. If a matching Herd/Valet certificate is installed,
its automatic detection takes priority: set `detectTls: false` in the existing
`laravel({...})` call to select the environment configuration. Keep the kit's
entry points and other plugin options intact.

## Verification

The regular Rust suite checks environment generation, the published host,
preservation of starter configuration, repeatability, custom-toolchain exclusion and template privacy.
An optional integration test exercises an explicitly supplied installed Laravel
Vite plugin without starting a development server or building an application:

```sh
FADOGEN_LARAVEL_VITE_PLUGIN=/absolute/path/node_modules/laravel-vite-plugin/dist/index.js \
  cargo test --locked --lib installed_laravel_vite_consumes_generated_https_configuration \
  -- --ignored --nocapture
```

It consumes the actual generated environment, including a certificate directory
with spaces and a dollar sign; checks HTTPS material, HMR host and CORS for the
three starter entry-point forms; and verifies that production configuration
resolution does not require local certificate files. It does not certify a
Safari session, live HMR delivery or certificate trust in the browser.

The implementation uses the native environment support in
[Laravel Vite's source](https://github.com/laravel/vite-plugin/blob/92c60c801fd472a183d5efb68223d78654b4590e/src/index.ts),
checked against installed versions 3.1.3 and 3.2.0. Laravel also documents
[explicit Vite HTTPS configuration](https://laravel.com/docs/13.x/vite#working-with-a-secure-development-server)
for servers other than Herd and Valet.
