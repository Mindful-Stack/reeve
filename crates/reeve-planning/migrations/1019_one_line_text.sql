-- Stored one-line text made one clean line, once, so every write can judge it strictly (GRA-968): item titles, story
-- criteria, web link titles and brief template names. The cleaning is the Jira importer's (`jira::adf::one_line`):
-- a bidirectional control is deleted, a run of spaces holding a control character or a line or paragraph separator
-- becomes one space, and the ends are trimmed. A title or name left empty becomes 'untitled'; an emptied criterion
-- is dropped. Record references are not touched: rewriting a path would not make it name a file.
CREATE FUNCTION pg_temp.one_line(t TEXT) RETURNS TEXT LANGUAGE sql IMMUTABLE AS $$
  SELECT regexp_replace(
    regexp_replace(
      regexp_replace(t, '[\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069]', '', 'g'),
      ' *[\u0001-\u001F\u007F-\u009F\u2028\u2029][ \u0001-\u001F\u007F-\u009F\u2028\u2029]*', ' ', 'g'),
    '^\s+|\s+$', '', 'g')
$$;
CREATE FUNCTION pg_temp.titled(t TEXT) RETURNS TEXT LANGUAGE sql IMMUTABLE AS $$
  SELECT COALESCE(NULLIF(pg_temp.one_line(t), ''), 'untitled')
$$;

UPDATE initiatives SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
UPDATE epics SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
UPDATE stories SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
UPDATE web_links SET title = pg_temp.titled(title) WHERE title <> pg_temp.one_line(title);
-- name_key is the trimmed, lowercased name; the deleted characters have no case, so it is cleaned the same way.
UPDATE brief_templates
SET name = pg_temp.titled(name), name_key = pg_temp.titled(name_key)
WHERE name <> pg_temp.one_line(name);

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
