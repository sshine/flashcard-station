-- The vocabulary archive: projects own dumps, dumps own sentences, and words
-- are a dictionary that every project shares, linked back to their contexts
-- one occurrence row at a time.

CREATE TABLE projects (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name        TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (name)
);

-- One pasted chunk: a movie's subtitles, a novel chapter, a single sentence.
-- The "entity" a word points back to, alongside the sentence it occurred in.
CREATE TABLE dumps (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id  UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    content     TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Sentences are lines, not paragraphs: what the flashcard and tutor contexts
-- quote, and what the slice-and-dice phase emits.
CREATE TABLE sentences (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    dump_id     UUID NOT NULL REFERENCES dumps (id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    text        TEXT NOT NULL,
    UNIQUE (dump_id, position)
);

-- The dictionary. One row per unique hanzi word across every project, filled
-- in by the enrichment phase: pinyin, a short gloss, its character class and
-- HSK level. NULLs mean "harvested, not yet looked up".
CREATE TABLE words (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    hanzi       TEXT NOT NULL,
    pinyin      TEXT,
    gloss       TEXT,
    char_class  TEXT,
    hsk_level   SMALLINT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (hanzi)
);

-- A word's trace back to its context: which sentence, from which dump, under
-- which project, at which position. The same word in fifty sentences is fifty
-- rows here and still one dictionary entry.
CREATE TABLE word_occurrences (
    sentence_id UUID NOT NULL REFERENCES sentences (id) ON DELETE CASCADE,
    dump_id     UUID NOT NULL REFERENCES dumps (id) ON DELETE CASCADE,
    project_id  UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    word_id     UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    PRIMARY KEY (sentence_id, position)
);

CREATE INDEX word_occurrences_word_idx ON word_occurrences (word_id);
CREATE INDEX word_occurrences_project_idx ON word_occurrences (project_id);

-- One FSRS card per word per project. Stability and difficulty are the
-- scheduler's memory state, stored as the two REAL columns the srs crate
-- describes; `due` is what the training screen queues on.
CREATE TABLE cards (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id      UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    word_id         UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    stability       DOUBLE PRECISION NOT NULL,
    difficulty      DOUBLE PRECISION NOT NULL,
    due             TIMESTAMPTZ NOT NULL,
    last_review     TIMESTAMPTZ,
    introduced_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (project_id, word_id)
);

CREATE INDEX cards_due_idx ON cards (project_id, due);

-- Every self-assessment, in the order it happened, with the memory state it
-- produced. This is the log a later optimizer trains the scheduler's weights
-- on, so it records more than the scheduling needs.
CREATE TABLE reviews (
    id          BIGSERIAL PRIMARY KEY,
    card_id     UUID NOT NULL REFERENCES cards (id) ON DELETE CASCADE,
    rating      SMALLINT NOT NULL CHECK (rating BETWEEN 1 AND 4),
    reviewed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    stability   DOUBLE PRECISION NOT NULL,
    difficulty  DOUBLE PRECISION NOT NULL
);

CREATE INDEX reviews_card_idx ON reviews (card_id, reviewed_at);
