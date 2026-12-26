use super::*;

#[async_trait]
impl EpicRepo for PgPlanningRepo {
    async fn insert_epic(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        e: &Epic,
        idem: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, RepoError> {
        let r = sqlx::query("INSERT INTO epics (key, title, initiative_key, brief, external_ref, discovery_at, discovery_by, version, idempotency_key, created_at, updated_at) VALUES ($1,$2,$3,$4,$7,$8,$9,1,$5,$6,$6) ON CONFLICT (idempotency_key) DO NOTHING")
            .bind(e.key().to_string()).bind(e.title()).bind(e.initiative().map(|k| k.to_string())).bind(e.brief()).bind(idem).bind(now).bind(e.external_ref()).bind(e.discovery().map(|d| d.at)).bind(e.discovery().map(|d| d.by.as_str())).execute(&mut **tx).await?;
        Ok(r.rows_affected() == 1)
    }
    async fn get_epic(&self, k: &Key) -> Result<Epic, RepoError> {
        get_epic_on(&self.pool, k).await
    }
    async fn get_epic_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        k: &Key,
    ) -> Result<Epic, RepoError> {
        get_epic_on(&mut **tx, k).await
    }
    async fn list_epics_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        initiative: Option<&Key>,
        include_closed: bool,
    ) -> Result<Vec<Epic>, RepoError> {
        Ok(sqlx::query(&format!("SELECT {EPIC_COLS} FROM epics WHERE ($1::text IS NULL OR initiative_key = $1) AND ($2 OR closed_at IS NULL) ORDER BY created_at, {BY_KEY_NUMBER}")).bind(initiative.map(|k| k.to_string())).bind(include_closed).fetch_all(&mut **tx).await?.iter().map(epic_from).collect())
    }
    async fn lock_epics_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        keys: &[Key],
    ) -> Result<Vec<Epic>, RepoError> {
        let keys: Vec<String> = keys.iter().map(ToString::to_string).collect();
        Ok(sqlx::query(&format!(
            "SELECT {EPIC_COLS} FROM epics WHERE key = ANY($1) ORDER BY key COLLATE \"C\" FOR NO KEY UPDATE"
        ))
        .bind(&keys)
        .fetch_all(&mut **tx)
        .await?
        .iter()
        .map(epic_from)
        .collect())
    }
    async fn epic_closed_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
    ) -> Result<bool, RepoError> {
        let closed: Option<Option<DateTime<Utc>>> =
            sqlx::query_scalar("SELECT closed_at FROM epics WHERE key = $1 FOR SHARE")
                .bind(key.to_string())
                .fetch_optional(&mut **tx)
                .await?;
        Ok(closed.ok_or(RepoError::NotFound)?.is_some())
    }
    async fn set_closure(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        key: &Key,
        closure: Option<&EpicClosure>,
        now: DateTime<Utc>,
    ) -> Result<i64, RepoError> {
        sqlx::query_scalar("UPDATE epics SET closed_at=$2, closed_by=$3, resolution=$4, merged_into=$5, version=version+1, updated_at=$6 WHERE key=$1 RETURNING version")
            .bind(key.to_string())
            .bind(closure.map(|c| c.at))
            .bind(closure.map(|c| c.by.as_str()))
            .bind(closure.map(|c| c.resolution.as_str()))
            .bind(closure.and_then(|c| c.merged_into.as_ref().map(ToString::to_string)))
            .bind(now)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(RepoError::NotFound)
    }
    async fn epic_keys_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        initiative: &Key,
    ) -> Result<Vec<Key>, RepoError> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT key FROM epics WHERE initiative_key = $1")
                .bind(initiative.to_string())
                .fetch_all(&mut **tx)
                .await?;
        Ok(rows.iter().map(|k| key(k)).collect())
    }
    async fn update_epic(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        e: &Epic,
        expected: i64,
        now: DateTime<Utc>,
    ) -> Result<(), RepoError> {
        let res = sqlx::query("UPDATE epics SET title=$2, initiative_key=$3, brief=$4, discovery_at=$5, discovery_by=$6, version=version+1, updated_at=$7, external_ref=$9 WHERE key=$1 AND version=$8")
            .bind(e.key().to_string()).bind(e.title()).bind(e.initiative().map(|k| k.to_string())).bind(e.brief()).bind(e.discovery().map(|d| d.at)).bind(e.discovery().map(|d| d.by.as_str())).bind(now).bind(expected).bind(e.external_ref()).execute(&mut **tx).await?;
        if res.rows_affected() == 1 {
            return Ok(());
        }
        let current: Option<i64> = sqlx::query_scalar("SELECT version FROM epics WHERE key = $1")
            .bind(e.key().to_string())
            .fetch_optional(&mut **tx)
            .await?;
        Err(current
            .map(|c| RepoError::Conflict { current: c })
            .unwrap_or(RepoError::NotFound))
    }
}
