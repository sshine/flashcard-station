-- Character breakdown exercise: every target word is split into its
-- characters, each with its own dictionary entry, a short memory aid and the
-- curated component edges that already exist in `character_components`.
--
-- The breakdown is generated with the set and stored, so the exercise page
-- never asks the model. Auxiliary character words go through the same shared
-- dictionary cache as every other word.
ALTER TABLE exercise_sets DROP CONSTRAINT exercise_sets_phase_check;
ALTER TABLE exercise_sets ADD CONSTRAINT exercise_sets_phase_check
    CHECK (phase IN ('queued', 'complex', 'breakdown', 'sentences', 'done'));

CREATE TABLE exercise_characters (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    set_id     UUID NOT NULL REFERENCES exercise_sets (id) ON DELETE CASCADE,
    word_id    UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    character  TEXT NOT NULL,
    pinyin     TEXT,
    gloss      TEXT,
    -- One short explanation of why the character means or sounds the way it
    -- does, computed from its components and dictionary meaning when generated.
    memory_aid TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (set_id, word_id, position)
);
