-- Tells the server at once that the library of a user changed, so that it can tell the clients that listen (`events.rs`).
--
-- `sync_next` is the one place that every change goes through. The message goes out where it gives a transaction its number, so
-- there is one for each transaction and user, and not for each row. PostgreSQL delivers it when the transaction commits, and
-- not at all after a rollback. It has the id of the user and nothing else: what changed is for `GET /api/sync` to say.
--
-- Only the PERFORM pg_notify is new. The rest is as in `0015_sync.sql`, where it is explained.
CREATE OR REPLACE FUNCTION sync_next(owner TEXT) RETURNS BIGINT LANGUAGE plpgsql AS $$
DECLARE
    held TEXT := current_setting('margin.sync', TRUE);
    n BIGINT;
BEGIN
    IF substr(held, strpos(held, ' ') + 1) = owner THEN
        RETURN split_part(held, ' ', 1)::bigint;
    END IF;
    INSERT INTO sync_state AS s (user_id) SELECT id FROM users WHERE id = owner
        ON CONFLICT (user_id) DO UPDATE
        SET rev = greatest(s.rev + 1, (extract(epoch FROM clock_timestamp()) * 1000)::bigint) RETURNING rev INTO n;
    IF n IS NOT NULL THEN
        PERFORM set_config('margin.sync', n || ' ' || owner, TRUE);
        PERFORM pg_notify('margin_changed', owner);
    END IF;
    RETURN n;
END $$;
