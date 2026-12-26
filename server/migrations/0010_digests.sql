-- The Daily Digest of each user: the documents that were chosen for one day. Two devices can have different dates, so
-- each day has a row of its own. A new selection deletes the old rows. See digest.rs.
CREATE TABLE digests (
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- In the time zone of the user.
    day DATE NOT NULL,
    -- The ids of the documents, in order. One that is deleted later stays here, and the answer leaves it out.
    feed_ids TEXT[] NOT NULL,
    later_ids TEXT[] NOT NULL,
    PRIMARY KEY (user_id, day)
);
