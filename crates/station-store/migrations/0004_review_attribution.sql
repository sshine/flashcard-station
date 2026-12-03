-- Which project performed each review: per-project stats need the attribution
-- even after a card's project changes, and the training screen already knows
-- the project when it posts the review.
ALTER TABLE reviews
    ADD COLUMN project_id UUID REFERENCES projects (id) ON DELETE SET NULL;

-- Historic rows: the card's project, which is where they were reviewed.
UPDATE reviews r
SET project_id = c.project_id
FROM cards c
WHERE c.id = r.card_id;

CREATE INDEX reviews_project_idx ON reviews (project_id, reviewed_at);
