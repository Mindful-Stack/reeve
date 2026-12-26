-- GRA-1054: the author edits or removes a comment. An edit keeps the comment's own time and sets `edited_at`; the
-- earlier text is kept by the edit's activity entry only. A removal keeps the row as a marker, so the thread and its
-- replies stay whole, and empties its body: who removed it is its author, so no column here holds an email
-- (kb/ADR-0019 R5).
ALTER TABLE comments
  ADD COLUMN edited_at TIMESTAMPTZ,
  ADD COLUMN removed_at TIMESTAMPTZ;
ALTER TABLE comments ADD CONSTRAINT comments_removed_has_no_body
  CHECK (removed_at IS NULL OR body = '');
