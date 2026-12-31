## What's new

- **Remove from the list.** Each product has a button to remove it, without opening
  it first.
- **Lasting failures are announced.** If the price of a product cannot be read for
  over a day, you get a notification, and the app shows since when.
- **Fairer checks.** A product that a store refuses no longer keeps the others from
  that store from being checked.
- **Safer updates.** The `latest` server image now changes only with releases.

## Updating from v0.2.0

Back up the server's data first: v0.2.0 cannot open it once updated. Update the
server and then the app. They also work with v0.2.0 of the other, without the news.

From v0.1.0, read the
[notes of v0.2.0](https://github.com/serbarrherr/price-scout/releases/tag/v0.2.0) too.

## Files

| File | What it is |
|---|---|
| `price-scout.apk` | App for Android 8 or later, 64-bit ARM |
| `compose.yaml`, `env.example` | Server with Docker (recommended) and its optional settings |
| `price-scout-server-linux-*.tar.gz` | Server as a single static binary, for x86-64 and ARM64 |
| `SHA256SUMS` | Checksums; verify with `sha256sum --check --ignore-missing SHA256SUMS` |

Setup instructions are in the [README](https://github.com/serbarrherr/price-scout#getting-started).
