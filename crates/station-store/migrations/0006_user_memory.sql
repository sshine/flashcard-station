-- A card is one person's memory of one word, not one project's: training a
-- word in a film makes it known in the novel too. `cards` keeps the memory
-- row and gains its owner; `project_id` stays behind as the origin — where the
-- card was first made. Which projects a word is *in* becomes a membership, so
-- a load can be unloaded without touching the memory it introduced.
--
-- Reviews keep pointing at the card and carry the project that performed the
-- review, so per-project statistics survive a shared memory.

-- An unloaded load is still history: its sentences, occurrences and words
-- stay, but it contributes nothing to the project until it is restored.
ALTER TABLE dumps ADD COLUMN unloaded_at TIMESTAMPTZ;

-- The owner, added nullable and filled from the card's project because the
-- table already holds the rows this migration must keep.
ALTER TABLE cards ADD COLUMN user_id UUID REFERENCES users (id) ON DELETE CASCADE;

UPDATE cards c
SET user_id = p.owner_id
FROM projects p
WHERE p.id = c.project_id;

ALTER TABLE cards ALTER COLUMN user_id SET NOT NULL;

-- Two projects of one owner may each hold a card for the same word; those are
-- two memories of one word now, and only one survives. The survivor is the
-- most recently reviewed, then the most stable, then the oldest, then the
-- smallest id: latest last_review, highest stability, fully deterministic.
CREATE TEMP TABLE card_merges ON COMMIT DROP AS
SELECT id AS duplicate_id, survivor_id
FROM (
    SELECT id,
           first_value(id) OVER (
               PARTITION BY user_id, word_id
               ORDER BY last_review DESC NULLS LAST, stability DESC, introduced_at ASC, id ASC
           ) AS survivor_id,
           row_number() OVER (
               PARTITION BY user_id, word_id
               ORDER BY last_review DESC NULLS LAST, stability DESC, introduced_at ASC, id ASC
           ) AS position
    FROM cards
) ranked
WHERE position > 1;

-- Reviews are the memory's history; a merge must not drop a single one, so
-- they move to the card that survives.
UPDATE reviews r
SET card_id = m.survivor_id
FROM card_merges m
WHERE r.card_id = m.duplicate_id;

DELETE FROM cards c
USING card_merges m
WHERE c.id = m.duplicate_id;

-- One card per word per person, whatever project it came from.
ALTER TABLE cards DROP CONSTRAINT cards_project_id_word_id_key;
ALTER TABLE cards ADD CONSTRAINT cards_user_word_key UNIQUE (user_id, word_id);

-- The origin project may be deleted; the memory it introduced may not.
ALTER TABLE cards ALTER COLUMN project_id DROP NOT NULL;
ALTER TABLE cards DROP CONSTRAINT cards_project_id_fkey;
ALTER TABLE cards
    ADD CONSTRAINT cards_project_id_fkey
    FOREIGN KEY (project_id) REFERENCES projects (id) ON DELETE SET NULL;

-- The queue now enters through a project's membership and finds the card by
-- its owner and word, so the per-project due index has no reader left.
DROP INDEX cards_due_idx;

-- A word's membership in a project: the layer an unload retires and a restore
-- brings back. `first_dump_id` is the load that first put the word here;
-- `retired_at` means no active load in this project holds it any more.
CREATE TABLE project_words (
    project_id    UUID NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    word_id       UUID NOT NULL REFERENCES words (id) ON DELETE CASCADE,
    first_dump_id UUID REFERENCES dumps (id) ON DELETE SET NULL,
    added_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    retired_at    TIMESTAMPTZ,
    PRIMARY KEY (project_id, word_id)
);

-- Every word the archive already knows belongs to its project: the first dump
-- that used it, and the moment that dump landed.
INSERT INTO project_words (project_id, word_id, first_dump_id, added_at)
SELECT DISTINCT ON (o.project_id, o.word_id)
       o.project_id,
       o.word_id,
       o.dump_id,
       d.created_at
FROM word_occurrences o
JOIN dumps d ON d.id = o.dump_id
ORDER BY o.project_id, o.word_id, d.created_at ASC, d.id ASC;
