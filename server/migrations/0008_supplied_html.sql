-- The HTML of a page that a client sent (the browser extension), until its `read_html` job has read it. The job deletes
-- the row in the transaction that ends it. A document that is deleted takes its jobs along, and they take their rows.
CREATE TABLE supplied_html (
    job_id BIGINT PRIMARY KEY REFERENCES jobs (id) ON DELETE CASCADE,
    html TEXT NOT NULL
);
