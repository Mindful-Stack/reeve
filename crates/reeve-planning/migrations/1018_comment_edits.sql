-- GRA-1054: the author edits or removes a comment. An edit keeps the comment's own time and sets `edited_at`; neither
-- the row nor the activity log keeps the earlier text. A removal keeps the row as a marker, so the thread and its
-- replies stay whole, and empties its body: who removed it is its author, so no column here holds an email
-- (kb/ADR-0019 R5). `revision` counts the comment's changes (1 as written, one more per edit or removal), so an edit
-- can name the revision it read and a stale one is refused.
ALTER TABLE comments
  ADD COLUMN edited_at TIMESTAMPTZ,
  ADD COLUMN removed_at TIMESTAMPTZ,
  ADD COLUMN revision BIGINT NOT NULL DEFAULT 1;
ALTER TABLE comments ADD CONSTRAINT comments_removed_has_no_body
  CHECK (removed_at IS NULL OR body = '');
