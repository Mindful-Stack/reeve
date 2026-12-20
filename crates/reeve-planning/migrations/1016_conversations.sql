-- kb/ADR-0034: one-level threads, splits, asks and mentions on comments. A thread's id is the id of its first
-- comment (R1); a split is named only on a first comment. Emails are plain text: no foreign key leaves planning
-- (kb/ADR-0010 R3). asks.withdrawn_by, ask_recipients.email and comment_mentions.email hold emails (kb/ADR-0019 R5).
ALTER TABLE comments
  ADD COLUMN thread_id BIGINT REFERENCES comments(id),
  ADD COLUMN split_from BIGINT REFERENCES comments(id),
  ADD COLUMN local_agent_session TEXT;
UPDATE comments SET thread_id = id;
ALTER TABLE comments ALTER COLUMN thread_id SET NOT NULL;
ALTER TABLE comments ADD CONSTRAINT comments_split_only_on_a_first_comment
  CHECK (split_from IS NULL OR thread_id = id);
CREATE INDEX comments_thread_idx ON comments (thread_id, at, id);
CREATE INDEX comments_split_from_idx ON comments (split_from) WHERE split_from IS NOT NULL;

CREATE TABLE asks (
  comment_id BIGINT PRIMARY KEY REFERENCES comments(id),
  answered_by BIGINT REFERENCES comments(id),
  withdrawn_at TIMESTAMPTZ,
  withdrawn_by TEXT,
  CHECK (answered_by IS NULL OR withdrawn_at IS NULL),
  CHECK ((withdrawn_at IS NULL) = (withdrawn_by IS NULL))
);
CREATE UNIQUE INDEX asks_answered_by_idx ON asks (answered_by) WHERE answered_by IS NOT NULL;

CREATE TABLE ask_recipients (
  comment_id BIGINT NOT NULL REFERENCES asks(comment_id),
  email TEXT NOT NULL,
  PRIMARY KEY (comment_id, email)
);
CREATE INDEX ask_recipients_email_idx ON ask_recipients (email, comment_id);

CREATE TABLE comment_mentions (
  comment_id BIGINT NOT NULL REFERENCES comments(id),
  email TEXT NOT NULL,
  PRIMARY KEY (comment_id, email)
);
