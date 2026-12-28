-- Apps now read changes from the price history instead of ntfy pushing them.
DROP TABLE outbox;

-- Apps remember the last id they saw, so ids must never be reused, not even
-- after deleting the newest rows. That is what AUTOINCREMENT guarantees.
CREATE TABLE new_price_history (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    product_id  INTEGER NOT NULL REFERENCES products (id) ON DELETE CASCADE,
    price_cents INTEGER,
    recorded_at INTEGER NOT NULL
) STRICT;
INSERT INTO new_price_history SELECT * FROM price_history;
DROP TABLE price_history;
ALTER TABLE new_price_history RENAME TO price_history;
CREATE INDEX price_history_by_product ON price_history (product_id, id);
