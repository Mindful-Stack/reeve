-- Stored one-line text made one clean line, once, so every write can judge it strictly (GRA-968): item titles, story
-- criteria, web link titles and brief template names. The cleaning is the Jira importer's (`jira::adf::one_line`):
-- a bidirectional control is deleted, a run of spaces holding a control character or a line or paragraph separator
-- becomes one space, and the ends are trimmed of what Rust's `trim` takes (Unicode White_Space, a no-break space too;
-- PostgreSQL's `\s` is narrower). A title or name left empty becomes 'untitled'; an emptied criterion
-- is dropped. Record references are not touched: rewriting a path would not make it name a file.
CREATE FUNCTION pg_temp.one_line(t TEXT) RETURNS TEXT LANGUAGE sql IMMUTABLE AS $$
  SELECT regexp_replace(
    regexp_replace(
      regexp_replace(t, '[\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069]', '', 'g'),
      ' *[\u0001-\u001F\u007F-\u009F\u2028\u2029][ \u0001-\u001F\u007F-\u009F\u2028\u2029]*', ' ', 'g'),
    '^[\u0009-\u000D\u0020\u0085\u00A0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]+|[\u0009-\u000D\u0020\u0085\u00A0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]+$', '', 'g')
$$;
CREATE FUNCTION pg_temp.titled(t TEXT) RETURNS TEXT LANGUAGE sql IMMUTABLE AS $$
  SELECT COALESCE(NULLIF(pg_temp.one_line(t), ''), 'untitled')
$$;

UPDATE initiatives SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
UPDATE epics SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
UPDATE stories SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
UPDATE web_links SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
-- name_key is the trimmed, lowercased name; the deleted characters have no case, so it is cleaned the same way. Two
-- names at one level can clean to one key (`Spec` and `Spec` with a direction mark, or two names of marks alone): a
-- name that needed no cleaning keeps it, then the lowest id; each later one is numbered (`Spec (2)`), so none is lost.
WITH cleaned AS (
  SELECT id, pg_temp.titled(name) AS name, pg_temp.titled(name_key) AS name_key, name <> pg_temp.one_line(name) AS changed,
         row_number() OVER (
           PARTITION BY level, pg_temp.titled(name_key) ORDER BY name <> pg_temp.one_line(name), id
         ) AS n
  FROM brief_templates
)
UPDATE brief_templates t
SET name = c.name || CASE WHEN c.n > 1 THEN ' (' || c.n || ')' ELSE '' END,
    name_key = c.name_key || CASE WHEN c.n > 1 THEN ' (' || c.n || ')' ELSE '' END
FROM cleaned c
WHERE t.id = c.id AND (c.changed OR c.n > 1);

UPDATE stories s
SET criteria = (
  SELECT COALESCE(jsonb_agg(jsonb_set(c, '{text}', to_jsonb(pg_temp.one_line(c->>'text'))) ORDER BY n), '[]'::jsonb)
  FROM jsonb_array_elements(s.criteria) WITH ORDINALITY AS e(c, n)
  WHERE pg_temp.one_line(c->>'text') <> ''
)
WHERE EXISTS (
  SELECT 1 FROM jsonb_array_elements(s.criteria) AS e(c) WHERE c->>'text' <> pg_temp.one_line(c->>'text')
);

DROP FUNCTION pg_temp.titled(TEXT);
DROP FUNCTION pg_temp.one_line(TEXT);
