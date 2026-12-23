-- Exercise generation gets the same fine-grained timeline as a paste: when the
-- worker claimed the set, when each phase finished, and how many target words
-- the current phase has processed. `word_count` stays the computed total.
ALTER TABLE exercise_sets
    ADD COLUMN started_at   TIMESTAMPTZ,
    ADD COLUMN complex_at   TIMESTAMPTZ,
    ADD COLUMN breakdown_at TIMESTAMPTZ,
    ADD COLUMN sentences_at TIMESTAMPTZ,
    ADD COLUMN phase_done   INTEGER NOT NULL DEFAULT 0;
