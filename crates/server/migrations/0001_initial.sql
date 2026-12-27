CREATE TABLE products (
    id         INTEGER PRIMARY KEY,
    url        TEXT    NOT NULL UNIQUE,
    title      TEXT    NOT NULL,
    checked_at INTEGER NOT NULL,
    last_error TEXT
) STRICT;

-- One row per change. A NULL price means the product was out of stock.
CREATE TABLE price_history (
    id          INTEGER PRIMARY KEY,
    product_id  INTEGER NOT NULL REFERENCES products (id) ON DELETE CASCADE,
    price_cents INTEGER,
    recorded_at INTEGER NOT NULL
) STRICT;

CREATE INDEX price_history_by_product ON price_history (product_id, id);

-- Notifications wait here until delivered, so none is lost if ntfy is down.
CREATE TABLE outbox (
    id         INTEGER PRIMARY KEY,
    product_id INTEGER NOT NULL REFERENCES products (id) ON DELETE CASCADE,
    message    TEXT    NOT NULL
) STRICT;
