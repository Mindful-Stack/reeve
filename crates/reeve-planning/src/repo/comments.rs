use super::*;

#[async_trait]
impl CommentRepo for PgPlanningRepo {
    async fn insert_comment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        on: &crate::CommentTarget,
        new: &crate::NewComment<'_>,
    ) -> Result<(i64, bool), RepoError> {
        if let Some(t) = new.thread {
            // kb/ADR-0034 R1: a reply joins a thread that exists and is on the same target.
            if self.lock_thread(tx, t).await?.as_ref() != Some(on) {
                return Err(RepoError::NotFound);
            }
        }
        let (story, decision, initiative, epic) = target_columns(on);
        // One sequence value for both columns: a first comment's thread is itself. ON CONFLICT has no target
        // because two unique keys can conflict (external_ref for imports, idempotency_key for callers).
        let inserted: Option<i64> = sqlx::query_scalar(
            "WITH n AS (SELECT nextval(pg_get_serial_sequence('comments','id')) AS id) \
             INSERT INTO comments (id, thread_id, split_from, local_agent_session, story_key, decision_id, \
               initiative_key, epic_key, author, body, at, external_ref, idempotency_key) \
             SELECT n.id, COALESCE($1, n.id), $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12 FROM n \
             ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(new.thread).bind(new.split_from).bind(new.local_agent_session)
        .bind(story).bind(decision).bind(initiative).bind(epic)
        .bind(new.author).bind(new.body).bind(new.at).bind(new.external_ref).bind(new.idempotency_key)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(id) = inserted {
            return Ok((id, true));
        }
        let id: Option<i64> = match (new.idempotency_key, new.external_ref) {
            (Some(k), _) => {
                sqlx::query_scalar("SELECT id FROM comments WHERE idempotency_key = $1 OR external_ref = $2 ORDER BY id LIMIT 1")
                    .bind(k).bind(new.external_ref).fetch_optional(&mut **tx).await?
            }
            (None, Some(r)) => {
                sqlx::query_scalar("SELECT id FROM comments WHERE external_ref = $1 ORDER BY id LIMIT 1")
                    .bind(r).fetch_optional(&mut **tx).await?
            }
            // Without a key or reference nothing can conflict, so a missing row is a bug, not a replay.
            (None, None) => return Err(RepoError::Db(sqlx::Error::RowNotFound)),
        };
        let id = id.ok_or(RepoError::Db(sqlx::Error::RowNotFound))?;
        Ok((id, false))
    }

    async fn lock_thread(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        thread: i64,
    ) -> Result<Option<crate::CommentTarget>, RepoError> {
        // FOR UPDATE, not NO KEY UPDATE: it must also conflict with the KEY SHARE a reply's foreign-key check takes.
        let row = sqlx::query(&format!(
            "SELECT {TARGET_COLS} FROM comments WHERE id = $1 AND thread_id = id FOR UPDATE"
        ))
        .bind(thread)
        .fetch_optional(&mut **tx)
        .await?;
        Ok(row.as_ref().map(target_from))
    }

    async fn comment_by_key(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &str,
    ) -> Result<Option<i64>, RepoError> {
        Ok(
            sqlx::query_scalar("SELECT id FROM comments WHERE idempotency_key = $1")
                .bind(key)
                .fetch_optional(&mut **tx)
                .await?,
        )
    }

    async fn comment_target(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
    ) -> Result<Option<crate::CommentTarget>, RepoError> {
        let row = sqlx::query(&format!("SELECT {TARGET_COLS} FROM comments WHERE id = $1"))
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
        Ok(row.as_ref().map(target_from))
    }
    async fn list_comments_for_story(
        &self,
        story: &Key,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError> {
        comments(&self.pool, "story_key = $1", story.to_string()).await
    }
    async fn list_comments_for_story_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        story: &Key,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError> {
        comments(&mut **tx, "story_key = $1", story.to_string()).await
    }
    async fn list_comments_for_decision(
        &self,
        id: i64,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError> {
        comments(&self.pool, "decision_id = $1::bigint", id.to_string()).await
    }
    async fn list_comments_for_item(
        &self,
        item: ItemType,
        on: &Key,
    ) -> Result<Vec<reeve_protocol::CommentDto>, RepoError> {
        let column = match item {
            ItemType::Initiative => "initiative_key = $1",
            ItemType::Epic => "epic_key = $1",
            ItemType::Story => "story_key = $1",
        };
        comments(&self.pool, column, on.to_string()).await
    }
}

const TARGET_COLS: &str = "story_key, decision_id, initiative_key, epic_key";

fn target_columns(
    on: &crate::CommentTarget,
) -> (Option<String>, Option<i64>, Option<String>, Option<String>) {
    match on {
        crate::CommentTarget::Item(ItemType::Story, k) => (Some(k.to_string()), None, None, None),
        crate::CommentTarget::Item(ItemType::Initiative, k) => {
            (None, None, Some(k.to_string()), None)
        }
        crate::CommentTarget::Item(ItemType::Epic, k) => (None, None, None, Some(k.to_string())),
        crate::CommentTarget::Decision(id) => (None, Some(*id), None, None),
    }
}

fn target_from(r: &sqlx::postgres::PgRow) -> crate::CommentTarget {
    use sqlx::Row;
    let k = |c: &str| r.get::<Option<String>, _>(c).map(|s| super::key(&s));
    if let Some(s) = k("story_key") {
        crate::CommentTarget::Item(ItemType::Story, s)
    } else if let Some(e) = k("epic_key") {
        crate::CommentTarget::Item(ItemType::Epic, e)
    } else if let Some(i) = k("initiative_key") {
        crate::CommentTarget::Item(ItemType::Initiative, i)
    } else {
        crate::CommentTarget::Decision(r.get("decision_id"))
    }
}
