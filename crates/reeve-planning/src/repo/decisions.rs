use super::*;

#[async_trait]
#[allow(clippy::too_many_arguments)]
impl DecisionRepo for PgPlanningRepo {
    async fn insert_decision(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        on: ItemType,
        on_key: &Key,
        title: &str,
        decider: &str,
        due: Option<NaiveDate>,
        reversibility: Option<Reversibility>,
        idem: &str,
        now: DateTime<Utc>,
    ) -> Result<(RequiredDecision, bool), RepoError> {
        let inserted = sqlx::query(&format!("INSERT INTO required_decisions (on_type, on_key, title, decider, due, reversibility, idempotency_key, created_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT (idempotency_key) DO NOTHING RETURNING {DECISION_COLS}"))
            .bind(item_type_str(on)).bind(on_key.to_string()).bind(title).bind(decider).bind(due).bind(reversibility.map(reversibility_str)).bind(idem).bind(now).fetch_optional(&mut **tx).await?;
        if let Some(r) = inserted {
            return Ok((decision_from(&r)?, true));
        }
        let r = sqlx::query(&format!(
            "SELECT {DECISION_COLS} FROM required_decisions WHERE idempotency_key = $1"
        ))
        .bind(idem)
        .fetch_one(&mut **tx)
        .await?;
        Ok((decision_from(&r)?, false))
    }
    async fn get_decision(&self, id: i64) -> Result<RequiredDecision, RepoError> {
        decision_by_id(&self.pool, id, false).await
    }
    async fn get_decision_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
    ) -> Result<RequiredDecision, RepoError> {
        decision_by_id(&mut **tx, id, false).await
    }
    async fn get_decision_for_update(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
    ) -> Result<RequiredDecision, RepoError> {
        decision_by_id(&mut **tx, id, true).await
    }
    async fn list_decisions_on(&self, on_key: &Key) -> Result<Vec<RequiredDecision>, RepoError> {
        decisions_on(&self.pool, on_key).await
    }
    async fn list_decisions_on_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        on_key: &Key,
    ) -> Result<Vec<RequiredDecision>, RepoError> {
        decisions_on(&mut **tx, on_key).await
    }
    async fn list_all_decisions(
        &self,
        include_closed: bool,
        with_record_only: bool,
    ) -> Result<Vec<RequiredDecision>, RepoError> {
        all_decisions(&self.pool, include_closed, with_record_only).await
    }
    async fn list_all_decisions_in(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        include_closed: bool,
    ) -> Result<Vec<RequiredDecision>, RepoError> {
        all_decisions(&mut **tx, include_closed, false).await
    }
    async fn save_decision(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        d: &RequiredDecision,
    ) -> Result<RequiredDecision, RepoError> {
        let row = sqlx::query(&format!("UPDATE required_decisions SET title=$2, decider=$3, due=$4, record_repo=$5, record_path=$6, record_id=$7, pr_url=$8, check_result=$9, checked_at=$10, closed_at=$11, closed_by=$12, closed_reason=$13, reversibility=$15, closed_kind=$16, closed_via=$17, version=version+1 WHERE id=$1 AND version=$14 RETURNING {DECISION_COLS}"))
            .bind(d.id()).bind(d.title()).bind(d.decider()).bind(d.due()).bind(d.record().map(|r| r.repo())).bind(d.record().map(|r| r.path())).bind(d.record().map(|r| r.record_id())).bind(d.pr_url())
            .bind(serde_json::to_value(d.check()).unwrap()).bind(d.checked_at()).bind(d.closed().map(|c| c.at)).bind(d.closed().map(|c| &c.by)).bind(d.closed().map(|c| &c.reason)).bind(d.version()).bind(d.reversibility().map(reversibility_str)).bind(d.closed().and_then(|c| c.kind).map(closure_kind_str)).bind(d.closed().and_then(|c| c.via).map(token_kind_str)).fetch_optional(&mut **tx).await?;
        if let Some(row) = row {
            return Ok(decision_from(&row)?);
        }
        let current: Option<i64> =
            sqlx::query_scalar("SELECT version FROM required_decisions WHERE id = $1")
                .bind(d.id())
                .fetch_optional(&mut **tx)
                .await?;
        Err(current
            .map(|c| RepoError::Conflict { current: c })
            .unwrap_or(RepoError::NotFound))
    }
    async fn touch_decision_checked(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: i64,
        at: DateTime<Utc>,
    ) -> Result<RequiredDecision, RepoError> {
        let row = sqlx::query(&format!(
            "UPDATE required_decisions SET checked_at = $2 WHERE id = $1 RETURNING {DECISION_COLS}"
        ))
        .bind(id)
        .bind(at)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(RepoError::NotFound)?;
        Ok(decision_from(&row)?)
    }
}

/// One decision by id, optionally with a row lock (not allowed in a READ ONLY transaction).
async fn decision_by_id<'e, E: sqlx::PgExecutor<'e>>(
    e: E,
    id: i64,
    for_update: bool,
) -> Result<RequiredDecision, RepoError> {
    let lock = if for_update { " FOR UPDATE" } else { "" };
    let r = sqlx::query(&format!(
        "SELECT {DECISION_COLS} FROM required_decisions WHERE id = $1{lock}"
    ))
    .bind(id)
    .fetch_optional(e)
    .await?
    .ok_or(RepoError::NotFound)?;
    Ok(decision_from(&r)?)
}
