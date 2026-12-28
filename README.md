# Price Scout

Self-hosted price tracker written in Rust. A small server on your own network
watches products in online stores and sends a push notification to your phone
when a price changes.

> **Status:** the server is working. The Android app is the next step; until
> then, products are managed through the HTTP API and notifications arrive in
> the [ntfy](https://ntfy.sh) app.

## Supported stores

| Store | Price read from |
|---|---|
| Amazon.es | Product page markup |
| LDLC, MediaMarkt.es, Neobyte | [schema.org](https://schema.org/Product) data embedded in the page |

Stores that turn automated requests away are not supported, and no attempt is
made to get around their protections.

## How it works

```text
 stores ◄── every few hours ── server ── price changed ──► ntfy ──► phone
                                 │
                              SQLite
```

| Crate | Purpose |
|---|---|
| [`crates/core`](crates/core) | Prices, supported stores and page parsing. No I/O. |
| [`crates/server`](crates/server) | Scheduler, storage, notifications and HTTP API. |

Some decisions worth pointing out:

- **Exact prices.** Amounts are integer cents, so rounding never looks like a
  price change.
- **No false alarms.** A blocked request or a redesigned page is recorded as a
  failed check. It never overwrites the last known price.
- **No lost notifications.** Each price change is saved in the same transaction
  as its notification, which stays queued until ntfy accepts it.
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

2. Generate the secrets and start the server. The rest of `.env` works as is:

   ```sh
   sed -i "s/^API_TOKEN=.*/API_TOKEN=$(openssl rand -hex 32)/
           s/^NTFY_TOPIC=.*/NTFY_TOPIC=price-scout-$(openssl rand -hex 8)/" .env
   chmod 600 .env
   docker compose up -d
   ```

3. In the ntfy app, subscribe to your topic on `http://<server-ip>:8090`.

4. Track a product:

   ```sh
   curl http://<server-ip>:8080/api/products \
     -H "Authorization: Bearer <API_TOKEN>" \
     -H "Content-Type: application/json" \
     -d '{"url": "https://www.amazon.es/dp/B00CWNMV4G"}'
   ```

To update, run `docker compose pull && docker compose up -d`.

Traffic is plain HTTP, meant for a trusted network. For access from outside, use
a VPN such as WireGuard or Tailscale rather than opening ports on your router.

## API

All routes except `/health` need the `Authorization: Bearer <API_TOKEN>` header.
Prices are in euro cents, `null` meaning out of stock; times are Unix seconds.

| Method | Path | Description |
|---|---|---|
| `GET` | `/api/products` | List tracked products |
| `POST` | `/api/products` | Track the product at `{"url": "..."}` |
| `DELETE` | `/api/products/{id}` | Stop tracking a product |
| `GET` | `/api/products/{id}/history` | Price changes, oldest first |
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

## License

Copyright (C) 2026 serbarrherr

Licensed under the [GNU Affero General Public License](LICENSE), version 3 or
later. You may use, modify and share this project, but if you distribute a
modified version, or let others use it over a network, you must offer them its
source code under the same license.
