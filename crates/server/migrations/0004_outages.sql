-- When the current run of failed checks began, or NULL if the last one went well.
ALTER TABLE products ADD COLUMN failing_since INTEGER;
UPDATE products SET failing_since = checked_at WHERE last_error IS NOT NULL;

-- When the store was last asked for the page. Unlike checked_at, it stays the
-- same when a check is skipped, so skipped products go first in the next round.
ALTER TABLE products ADD COLUMN requested_at INTEGER NOT NULL DEFAULT 0;
UPDATE products SET requested_at = checked_at;

-- Products that have been failing for long enough to tell their followers. Ids
-- come from the same sequence as price_history, as apps follow both in one feed.
CREATE TABLE outages (
    id         INTEGER PRIMARY KEY,
    product_id INTEGER NOT NULL UNIQUE REFERENCES products (id) ON DELETE CASCADE
) STRICT;
