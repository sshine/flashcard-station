-- A paste's script preference, chosen per browser setting and carried on
-- the job so the worker can extend the slicing prompt with it.
--
-- `any` is the historical behaviour: keep each word in the script it arrived
-- in. `simplified` and `traditional` ask the model to convert the words
-- before indexing, so a transcript that mis-detects the script cannot leave
-- the learner's dictionary in the other one.
ALTER TABLE ingest_jobs
    ADD COLUMN script TEXT NOT NULL DEFAULT 'any'
        CHECK (script IN ('simplified', 'traditional', 'any'));
