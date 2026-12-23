-- The sentence rebuild exercise now stores word-level tokens with pinyin and
-- their coarse/medium group ids, plus the fixed punctuation gaps, so the
-- screen can offer three granularities without guessing Chinese word
-- segmentation or pinyin in the browser.
--
-- `layout` is NULL for rows generated before this migration; those keep their
-- legacy `parts` and degrade to a coarse-only exercise.
ALTER TABLE exercise_sentences ADD COLUMN layout JSONB;
