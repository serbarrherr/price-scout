# Price Scout

Self-hosted price tracker written in Rust. A small server on your own network
watches products in online stores and lets your phone know when a price changes.

> **Status:** the server is ready to use. The Android app is in testing.

## Supported stores

| Store | Price read from |
|---|---|
| Amazon.es | Product page markup |
| LDLC, MediaMarkt.es, Neobyte | [schema.org](https://schema.org/Product) data embedded in the page |

Stores that turn automated requests away are not supported, and no attempt is
made to get around their protections.

## How it works

```text
 stores ◄── every few hours ── server ◄── Tailscale ── Android app
                                 │
                              SQLite
```

| Crate | Purpose |
|---|---|
| [`crates/core`](crates/core) | Prices, supported stores and page parsing. No I/O. |
| [`crates/server`](crates/server) | Scheduler, storage and HTTP API. |
| [`crates/client`](crates/client) | API client, tested against the real server. |
| [`app`](app) | Android app: [Tauri](https://tauri.app) interface and a native worker for notifications. |

Some decisions worth pointing out:

- **Exact prices.** Amounts are integer cents, so rounding never looks like a
  price change.
- **No false alarms.** A blocked request or a redesigned page is recorded as a
  failed check. It never overwrites the last known price.
- **No lost notifications.** The app asks for everything after the last change it
  saw, so nothing is missed while the phone is offline. No third-party push
  service is involved.
- **Light on the battery.** Prices change a few times a day at most, so the app
  asks every 15 minutes or so instead of keeping a connection open.
- **Safe fetching.** The server requests URLs supplied by users from inside a
  home network, so only an allowlist of store hosts is accepted, and every
  redirect is checked against it.
- **Considerate scraping.** Requests are spaced out, and a store that refuses
  one is left alone until the next round.

## Getting started

You need Docker with Compose, on an x86-64 or ARM64 machine. There is no need to
clone the repository.

1. Download the Compose file and the settings template:

   ```sh
   mkdir price-scout && cd price-scout
   curl -fsSL https://raw.githubusercontent.com/serbarrherr/price-scout/main/compose.yaml -o compose.yaml
   curl -fsSL https://raw.githubusercontent.com/serbarrherr/price-scout/main/.env.example -o .env
   ```

2. Generate the API token and start the server. The rest of `.env` works as is:

   ```sh
   sed -i "s/^API_TOKEN=.*/API_TOKEN=$(openssl rand -hex 32)/" .env
   chmod 600 .env
   docker compose up -d
   ```

3. Track a product:

   ```sh
   curl http://localhost:9929/api/products \
     -H "Authorization: Bearer <API_TOKEN>" \
     -H "Content-Type: application/json" \
     -d '{"url": "https://www.amazon.es/dp/B00CWNMV4G"}'
   ```

4. The server only listens on its own machine. To reach it from your phone, share
   it with your private [Tailscale](https://tailscale.com) network, which also
   provides HTTPS:

   ```sh
   tailscale serve --bg 9929
   ```

5. Install `price-scout.apk` from the
   [releases page](https://github.com/serbarrherr/price-scout/releases), then enter the `https://….ts.net` address shown by that command and your
   `API_TOKEN`.

To update, run `docker compose pull && docker compose up -d`.

## Security

- **Network.** The server listens only on its own machine and is meant to be shared
  through a private network, never exposed to the internet. Every route needs a
  token of at least 32 characters, compared in constant time.
- **Untrusted pages.** Store pages are treated as hostile: size, time and redirects
  are limited, parsing cannot run away, and titles are stripped of hidden characters.
- **Injection.** SQL queries are fixed at compile time and values are always bound.
  The interface never builds HTML from data, and a strict content security policy
  blocks any script that is not part of the app.
- **App.** Only `https` servers are accepted. The token stays in the app's private
  storage, out of backups, and links open only on supported stores.
- **Container.** Runs as an unprivileged user on a read-only file system, without
  Linux capabilities and with memory and process limits.
- **Dependencies.** Checked against the RustSec database on every change and weekly.

## API

All routes except `/health` need the `Authorization: Bearer <API_TOKEN>` header.
Prices are in euro cents, `null` meaning out of stock; times are Unix seconds.

| Method | Path | Description |
|---|---|---|
| `GET` | `/api/products` | List tracked products |
| `POST` | `/api/products` | Track the product at `{"url": "..."}` |
| `DELETE` | `/api/products/{id}` | Stop tracking a product |
| `GET` | `/api/products/{id}/history` | Price changes, oldest first |
| `GET` | `/api/notifications?after={id}` | Notifications after a change; without `after`, only the current `last_id` |
| `GET` | `/health` | Liveness check |

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

Tests run offline. To check a parser against a page saved from a real store:

```sh
cargo run --example parse_page -- <product-url> <page.html>
```

To try local changes in a container, build the image under the name Compose uses:

```sh
docker build -t ghcr.io/serbarrherr/price-scout:latest .
docker compose up -d
```

### Android app

Besides Rust, it needs a JDK (17 or later), the Android SDK and NDK, and the Tauri
command-line tool (`cargo install tauri-cli`). With `ANDROID_HOME` and `NDK_HOME`
set:

```sh
rustup target add aarch64-linux-android
cd app
cargo tauri android build --debug --apk --target aarch64
```

## License

Copyright (C) 2026 serbarrherr

Licensed under the [GNU Affero General Public License](LICENSE), version 3 or
later. You may use, modify and share this project, but if you distribute a
modified version, or let others use it over a network, you must offer them its
source code under the same license.
