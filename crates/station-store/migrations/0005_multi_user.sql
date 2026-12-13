-- Multi-user: everything the archive holds belongs to one person.
--
-- Users are keyed by the identity provider's subject, the one claim that is
-- stable across a rename or an email change. Projects and dictionary entries
-- carry the owner; dumps, sentences, occurrences, cards and reviews reach it
-- through their project or word and need no column of their own.
--
-- The old data has no owner. It becomes one legacy user's, and the first
-- real login adopts it (station-store's `sign_in`); until then every row is
-- still reachable by the id it always had.

CREATE TABLE users (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    subject    TEXT NOT NULL UNIQUE,
    email      TEXT,
    name       TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- What the model said a word means, cached for every user. This is the one
-- deliberately global table beside `users`: it holds synthetic dictionary
-- data only — no user, project, sentence or occurrence — so two people who
-- harvest the same word pay for one lookup. `folded` is the simplified form
-- `lookup_key` produces; an exact `hanzi` wins, and a folded hit is used only
-- when it names exactly one row (發/髮 both fold to 发, and guessing between
-- them would put the wrong gloss on a card).
CREATE TABLE dictionary_cache (
    hanzi      TEXT PRIMARY KEY,
    folded     TEXT NOT NULL,
    pinyin     TEXT NOT NULL,
    gloss      TEXT NOT NULL,
    char_class TEXT NOT NULL,
    hsk_level  SMALLINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX dictionary_cache_folded_idx ON dictionary_cache (folded);

-- The owner every pre-existing row is assigned to. No login can produce this
-- subject: the provider's subjects are opaque ids, not this name.
INSERT INTO users (subject, name) VALUES ('legacy-owner', 'Legacy owner');

-- Owner columns: added nullable, filled, then made NOT NULL, because the
-- tables already hold the rows this migration must keep.
ALTER TABLE projects ADD COLUMN owner_id UUID REFERENCES users (id) ON DELETE CASCADE;
UPDATE projects SET owner_id = (SELECT id FROM users WHERE subject = 'legacy-owner');
ALTER TABLE projects ALTER COLUMN owner_id SET NOT NULL;

-- A name is unique per owner now: two people may each have a "Main".
ALTER TABLE projects DROP CONSTRAINT projects_name_key;
ALTER TABLE projects ADD CONSTRAINT projects_owner_name_key UNIQUE (owner_id, name);

-- The dictionary is per user. The same hanzi may exist once per owner, and
-- an owner's words are invisible to every other owner's enrichment.
ALTER TABLE words ADD COLUMN owner_id UUID REFERENCES users (id) ON DELETE CASCADE;
UPDATE words SET owner_id = (SELECT id FROM users WHERE subject = 'legacy-owner');
ALTER TABLE words ALTER COLUMN owner_id SET NOT NULL;

ALTER TABLE words DROP CONSTRAINT words_hanzi_key;
ALTER TABLE words ADD CONSTRAINT words_owner_hanzi_key UNIQUE (owner_id, hanzi);
