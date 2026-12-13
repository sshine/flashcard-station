-- Dialogue analysis, opt-in per paste.
--
-- A pasted textbook dialogue looks exactly like a pasted conversation, so the
-- learner says which one it was. `analysis_mode` records that on the job and
-- on the dump it becomes; `text` is the ordinary paste and `dialogue` asks the
-- pipeline for difficulty hints.
ALTER TABLE ingest_jobs
    ADD COLUMN analysis_mode TEXT NOT NULL DEFAULT 'text'
        CHECK (analysis_mode IN ('text', 'dialogue'));

ALTER TABLE dumps
    ADD COLUMN analysis_mode TEXT NOT NULL DEFAULT 'text'
        CHECK (analysis_mode IN ('text', 'dialogue'));

-- Words the analysis suspected the learner struggled with. These are hints,
-- not assessments: they are a prior for ordering new material, and they are
-- deliberately a table of their own so nothing can mistake one for a review.
-- `owner_id` is redundant with the project but makes the ownership check the
-- same shape as everywhere else.
CREATE TABLE word_hints (
    id         BIGSERIAL PRIMARY KEY,
    owner_id   UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    word_id    UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    dump_id    UUID NOT NULL REFERENCES dumps (id) ON DELETE CASCADE,
    -- repeated | asked_to_explain | self_correction | code_switching | avoided
    signal     TEXT NOT NULL,
    -- The model's own confidence, 0 to 1.
    confidence DOUBLE PRECISION NOT NULL CHECK (confidence >= 0 AND confidence <= 1),
    -- A bounded quote from the dialogue, never the whole transcript.
    evidence   TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- One hint per word per dialogue: a word repeated in one paste is still
    -- one suspicion, and a second analysis must not stack rows.
    UNIQUE (project_id, word_id, dump_id)
);

CREATE INDEX word_hints_project_idx ON word_hints (project_id, word_id);
CREATE INDEX word_hints_owner_idx ON word_hints (owner_id);
