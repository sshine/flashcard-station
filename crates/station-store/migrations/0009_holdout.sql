-- The holdout evaluation (#16): a frozen pool of a learner's words that no
-- scheduler may teach, and the probe reviews that test it.
--
-- The pool is keyed by `(owner, word)` and drawn once. It is deliberately not
-- keyed by an algorithm: switching the ordering or the scheduler changes the
-- queue, never the pool. `algorithm` records what was active when the pool was
-- drawn, and every probe records its own algorithm and version, so a mid-run
-- upgrade cannot be averaged away.

CREATE TABLE holdout_items (
    owner_id          UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    word_id           UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    -- What was active when the pool was drawn. The pool is not redrawn when
    -- this changes.
    algorithm         TEXT NOT NULL,
    algorithm_version TEXT NOT NULL,
    -- The stratum this word was sampled from: 'hsk-1'..'hsk-6' when the
    -- lookup knew the level, otherwise a frequency band ('rare', 'uncommon',
    -- 'common', 'frequent').
    stratum           TEXT NOT NULL,
    -- Occurrences in the learner's texts at assignment. Kept so the stratum
    -- can be audited or re-analysed without replaying the archive.
    frequency         INTEGER NOT NULL,
    -- The deterministic seed the pool was drawn with, recorded so the same
    -- pool can be reproduced from the database alone.
    seed              BIGINT NOT NULL,
    assigned_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Set when the word is scheduled, reviewed normally or appears in a new
    -- paste after assignment. A contaminated item is excluded from the
    -- analysis and the count is reported, so a shrunken holdout never lies.
    contaminated_at   TIMESTAMPTZ,
    PRIMARY KEY (owner_id, word_id)
);

CREATE INDEX holdout_items_owner_idx ON holdout_items (owner_id);

-- Probes are reviews too, but the other kind: no card, no FSRS memory, and
-- `is_probe` is what keeps them out of every ordinary retention, lapse and
-- streak query. Existing rows become ordinary reviews and are backfilled with
-- the owner and word their card already reaches.
ALTER TABLE reviews
    ADD COLUMN owner_id UUID REFERENCES users (id) ON DELETE CASCADE,
    ADD COLUMN word_id UUID REFERENCES words (id) ON DELETE CASCADE,
    ADD COLUMN is_probe BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN probe_day SMALLINT,
    ADD COLUMN elapsed_days DOUBLE PRECISION,
    ADD COLUMN algorithm TEXT,
    ADD COLUMN algorithm_version TEXT;

ALTER TABLE reviews ALTER COLUMN card_id DROP NOT NULL;
ALTER TABLE reviews ALTER COLUMN stability DROP NOT NULL;
ALTER TABLE reviews ALTER COLUMN difficulty DROP NOT NULL;

UPDATE reviews r
SET owner_id = p.owner_id, word_id = c.word_id
FROM cards c
JOIN projects p ON p.id = c.project_id
WHERE c.id = r.card_id;

ALTER TABLE reviews ALTER COLUMN owner_id SET NOT NULL;
ALTER TABLE reviews ALTER COLUMN word_id SET NOT NULL;

-- An ordinary review has a card and memory state; a probe has neither, and
-- must name the interval it probed. The database, not a convention, is what
-- stops a probe from reaching the scheduler.
ALTER TABLE reviews ADD CONSTRAINT reviews_probe_shape CHECK (
    (
        is_probe
        AND card_id IS NULL
        AND stability IS NULL
        AND difficulty IS NULL
        AND probe_day IS NOT NULL
        AND elapsed_days IS NOT NULL
        AND algorithm IS NOT NULL
        AND algorithm_version IS NOT NULL
    )
    OR (
        NOT is_probe
        AND card_id IS NOT NULL
        AND stability IS NOT NULL
        AND difficulty IS NOT NULL
        AND probe_day IS NULL
        AND elapsed_days IS NULL
    )
);

-- One probe per item per fixed interval, so a retried request cannot inflate n.
CREATE UNIQUE INDEX reviews_probe_once_idx
    ON reviews (owner_id, word_id, probe_day)
    WHERE is_probe;

CREATE INDEX reviews_owner_idx ON reviews (owner_id, reviewed_at);
