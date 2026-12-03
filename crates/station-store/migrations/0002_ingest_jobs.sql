-- A paste is a job: the request that starts it returns immediately, the work
-- outlives the connection, and a reload or a navigated-away tab can rejoin it
-- by id. One row per paste.
CREATE TABLE ingest_jobs (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id       UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    text             TEXT NOT NULL,
    -- queued | running | done | failed | cancelled
    status           TEXT NOT NULL DEFAULT 'queued',
    -- queued | slicing | indexed | enriching | done
    phase            TEXT NOT NULL DEFAULT 'queued',
    sentences        INT,
    words            INT,
    new_words        INT,
    enriched         BIGINT NOT NULL DEFAULT 0,
    note             TEXT,
    error            TEXT,
    cancel_requested BOOLEAN NOT NULL DEFAULT false,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- The queue reads the oldest queued row; the screens look up the newest job
-- of one project.
CREATE INDEX ingest_jobs_queued ON ingest_jobs (created_at) WHERE status = 'queued';
CREATE INDEX ingest_jobs_project ON ingest_jobs (project_id, created_at DESC);
