-- Exercises: textbook-shaped practice for the words a learner keeps failing,
-- generated once by the model and stored so the exercise page never waits on
-- the gateway.
--
-- A set is one manual generation run over chosen project words. The sentence
-- artifacts belong to the set and are generated anew each time; the word
-- complex (auxiliary words that share a character with the hard word or sit
-- in its collocation field) is cached per project and word and reused while
-- it is sufficient.
CREATE TABLE exercise_sets (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id    UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    project_id  UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    -- queued | running | done | failed
    status      TEXT NOT NULL DEFAULT 'queued'
                CHECK (status IN ('queued', 'running', 'done', 'failed')),
    -- queued | complex | sentences | done
    phase       TEXT NOT NULL DEFAULT 'queued'
                CHECK (phase IN ('queued', 'complex', 'sentences', 'done')),
    note        TEXT,
    error       TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ
);

CREATE INDEX exercise_sets_project_idx ON exercise_sets (project_id, created_at DESC);
CREATE INDEX exercise_sets_queued_idx ON exercise_sets (created_at) WHERE status = 'queued';

-- Which words the set was generated for, in the order the screen showed them.
CREATE TABLE exercise_set_words (
    set_id   UUID NOT NULL REFERENCES exercise_sets (id) ON DELETE CASCADE,
    word_id  UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (set_id, word_id)
);

-- Words exercises introduced into a project: they belong to the project's
-- auxiliary vocabulary, never to its flashcard deck and never to its main
-- dictionary listing. Promoting one to a card is a separate, explicit act.
CREATE TABLE project_auxiliary_words (
    project_id UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    word_id    UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    added_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, word_id)
);

-- The word complex: the auxiliary words around one target, with why they are
-- related. Cached per project and target; flattened into an exercise page.
CREATE TABLE word_complex_words (
    project_id     UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    target_word_id UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    word_id        UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    -- shared-character | semantic | phonetic | collocate | measure | related
    relation       TEXT NOT NULL,
    reason         TEXT NOT NULL,
    PRIMARY KEY (project_id, target_word_id, word_id)
);

-- One generated sentence per target word per set. `parts` is the sentence
-- split into the chunks the shuffle-and-rebuild exercise hands out; their
-- concatenation is the sentence itself.
CREATE TABLE exercise_sentences (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    set_id      UUID NOT NULL REFERENCES exercise_sets (id) ON DELETE CASCADE,
    word_id     UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    sentence    TEXT NOT NULL,
    translation TEXT NOT NULL,
    parts       TEXT[] NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (set_id, word_id)
);
