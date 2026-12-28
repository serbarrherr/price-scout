## What's new

- **User accounts.** Log in with a user name and password instead of the API token.
  The app creates the administrator the first time it connects to a server.
- **User management.** The administrator adds people from the app, resets their
  passwords and blocks or deletes them.
- **Separate lists.** Everyone follows their own products and is only notified about
  those.
- **Simpler setup.** The server starts with just `compose.yaml`; `.env` is optional.

## Updating from v0.1.0

Update the server and the app together, as neither works with the older version of
the other. Back up the server's data first: v0.1.0 cannot open it once updated.

Create the administrator right after updating. The products you had, with their
history, become theirs. `API_TOKEN` is no longer used and can be deleted from `.env`.

## Files

| File | What it is |
|---|---|
| `price-scout.apk` | App for Android 8 or later, 64-bit ARM |
| `compose.yaml`, `env.example` | Server with Docker (recommended) and its optional settings |
| `price-scout-server-linux-*.tar.gz` | Server as a single static binary, for x86-64 and ARM64 |
| `SHA256SUMS` | Checksums; verify with `sha256sum --check --ignore-missing SHA256SUMS` |

Setup instructions are in the [README](https://github.com/serbarrherr/price-scout#getting-started).
