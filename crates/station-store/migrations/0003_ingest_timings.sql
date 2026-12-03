-- The paste screen shows each step's wall time, so the row records when each
-- phase began and ended; the dump id links the load to its dictionary page.
ALTER TABLE ingest_jobs
    ADD COLUMN started_at  TIMESTAMPTZ,
    ADD COLUMN sliced_at   TIMESTAMPTZ,
    ADD COLUMN indexed_at  TIMESTAMPTZ,
    ADD COLUMN enriched_at TIMESTAMPTZ,
    ADD COLUMN finished_at TIMESTAMPTZ,
    ADD COLUMN dump_id     UUID;
