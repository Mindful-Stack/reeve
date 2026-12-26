-- Closing an epic (GRA-570): when and by whom, why (completed, dropped, or merged into another epic), and the epic it
-- was merged into. All null while the epic is open; reopening clears them. Only the close and reopen statements name
-- these columns, so an edit or the discovery mark cannot drop a closing.
ALTER TABLE epics
  ADD COLUMN closed_at TIMESTAMPTZ,
  ADD COLUMN closed_by TEXT,
  ADD COLUMN resolution TEXT CHECK (resolution IN ('completed','dropped','merged')),
  ADD COLUMN merged_into TEXT REFERENCES epics(key);
ALTER TABLE epics ADD CONSTRAINT epics_closing_whole CHECK (
  (closed_at IS NULL) = (closed_by IS NULL)
  AND (closed_at IS NULL) = (resolution IS NULL)
  AND (merged_into IS NOT NULL) = (resolution IS NOT DISTINCT FROM 'merged')
  AND merged_into IS DISTINCT FROM key
);
CREATE INDEX epics_merged_into_idx ON epics (merged_into) WHERE merged_into IS NOT NULL;
