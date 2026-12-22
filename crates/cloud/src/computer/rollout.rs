//! Which computers this module looks at, and what it has found so far.
use super::*;

/// The environment's word over every computer. It can only take away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Every computer goes back to the older code.
    Off,
    /// No computer is run by the controller; it may still compare.
    Shadow,
    /// The rollout table decides.
    On,
}
impl Switch {
    pub const ENV: &str = "ZUSE_COMPUTER_CONTROLLER";
    pub fn from_env() -> anyhow::Result<Self> {
        Self::parse(std::env::var(Self::ENV).ok().as_deref())
    }
    /// An unreadable word is an error, not a guess about who runs computers.
    pub fn parse(word: Option<&str>) -> anyhow::Result<Self> {
        match word.map(str::trim) {
            None | Some("" | "on") => Ok(Self::On),
            Some("shadow") => Ok(Self::Shadow),
            Some("off") => Ok(Self::Off),
            Some(other) => anyhow::bail!("{} must be on, shadow or off, not {other}", Self::ENV),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    /// A person or a team.
    Account(String),
    Workspace(String),
}
impl Scope {
    fn parts(&self) -> (&'static str, &str) {
        match self {
            Self::All => ("all", ""),
            Self::Account(id) => ("account", id),
            Self::Workspace(id) => ("workspace", id),
        }
    }
}

/// How often one kind of difference was seen.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Difference {
    pub verdict: String,
    pub legacy: String,
    pub controller: String,
    pub because: String,
    /// Operations it was seen in, and on how many computers.
    pub operations: i64,
    pub computers: i64,
    /// The longest one lasted this long. A few seconds is only timing.
    pub longest_ms: i64,
    pub last_at: i64,
    /// One of them, to look at.
    pub example_computer: String,
    pub example_reference: String,
}
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub since: Millis,
    /// Computers per mode now.
    pub modes: Vec<(String, i64)>,
    /// Operations of the older code that were compared, and their computers.
    pub operations: i64,
    pub computers: i64,
    /// Operations without a single unexpected difference.
    pub agreed: i64,
    pub differences: Vec<Difference>,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Shadow => "shadow",
            Self::Controller => "controller",
        }
    }
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Legacy, Self::Shadow, Self::Controller]
            .into_iter()
            .find(|mode| mode.word() == word)
    }
}

impl Controller {
    /// Sets the mode of a computer, an account or team, or everybody.
    /// `None` removes the word, so the wider scope decides again.
    pub async fn set_mode(
        &self,
        scope: &Scope,
        mode: Option<Mode>,
        now: Millis,
    ) -> Result<(), ApiError> {
        let (scope, id) = scope.parts();
        match mode {
            Some(mode) => {
                sqlx::query("INSERT INTO zuse_rust_computer_rollout(scope,scope_id,mode,updated_at) VALUES($1,$2,$3,$4) ON CONFLICT(scope,scope_id) DO UPDATE SET mode=excluded.mode,updated_at=excluded.updated_at")
                    .bind(scope).bind(id).bind(mode.word()).bind(now).execute(&self.pool).await?
            }
            None => {
                sqlx::query("DELETE FROM zuse_rust_computer_rollout WHERE scope=$1 AND scope_id=$2")
                    .bind(scope).bind(id).execute(&self.pool).await?
            }
        };
        Ok(())
    }

    /// Brings every computer to the mode its rollout row asks for, and makes
    /// the ones whose workspace changed due. One statement each, no other
    /// table is written.
    pub async fn apply_rollout(&self, switch: Switch, now: Millis) -> Result<u64, ApiError> {
        let (shadow, controller) = match switch {
            Switch::Off => ("legacy", "legacy"),
            Switch::Shadow => ("shadow", "shadow"),
            Switch::On => ("shadow", "controller"),
        };
        let moved = sqlx::query("WITH asked AS (SELECT w.workspace_id,COALESCE((w.request_config->>'runtimeGeneration')::bigint,1) AS generation,COALESCE((SELECT r.mode FROM zuse_rust_computer_rollout r WHERE (r.scope='workspace' AND r.scope_id=w.workspace_id) OR (r.scope='account' AND r.scope_id=w.account_id) OR r.scope='all' ORDER BY CASE r.scope WHEN 'workspace' THEN 0 WHEN 'account' THEN 1 ELSE 2 END LIMIT 1),'legacy') AS mode FROM api_cloud_workspaces w WHERE w.state<>'deleted'), wanted AS (SELECT workspace_id,generation,CASE mode WHEN 'shadow' THEN $1 WHEN 'controller' THEN $2 ELSE 'legacy' END AS mode FROM asked) INSERT INTO zuse_rust_computers AS c(workspace_id,generation,mode,desired_presence,desired_reason,due_at,created_at,updated_at) SELECT n.workspace_id,n.generation,n.mode,'asleep','rollout',$3,$3,$3 FROM wanted n LEFT JOIN zuse_rust_computers h USING(workspace_id) WHERE CASE WHEN h.workspace_id IS NULL THEN n.mode<>'legacy' ELSE h.mode<>n.mode END ON CONFLICT(workspace_id) DO UPDATE SET mode=excluded.mode,due_at=excluded.due_at,updated_at=GREATEST(c.updated_at+1,excluded.updated_at)")
            .bind(shadow).bind(controller).bind(now).execute(&self.pool).await?.rows_affected();
        sqlx::query("UPDATE zuse_rust_computers c SET due_at=LEAST(c.due_at,$1) FROM api_cloud_workspaces w WHERE w.workspace_id=c.workspace_id AND c.mode<>'legacy' AND c.due_at>$1 AND c.source_revision IS DISTINCT FROM w.revision")
            .bind(now).execute(&self.pool).await?;
        Ok(moved)
    }

    /// What was compared since `since`, differences first.
    pub async fn report(&self, since: Millis) -> Result<Report, ApiError> {
        let modes = sqlx::query_as(
            "SELECT mode,count(*) FROM zuse_rust_computers GROUP BY mode ORDER BY mode",
        )
        .fetch_all(&self.pool)
        .await?;
        let (operations, computers, agreed): (i64, i64, i64) = sqlx::query_as("SELECT count(*),count(DISTINCT workspace_id),count(*) FILTER (WHERE NOT differs) FROM (SELECT workspace_id,reference,bool_or(verdict='different') AS differs FROM zuse_rust_computer_comparisons WHERE last_at>=$1 GROUP BY workspace_id,reference) o")
            .bind(since).fetch_one(&self.pool).await?;
        let rows: Vec<serde_json::Value> = sqlx::query_scalar("SELECT jsonb_build_object('verdict',verdict,'legacy',legacy,'controller',controller,'because',because,'operations',count(*),'computers',count(DISTINCT workspace_id),'longestMs',max(last_at-first_at),'lastAt',max(last_at),'exampleComputer',(array_agg(workspace_id ORDER BY last_at DESC))[1],'exampleReference',(array_agg(reference ORDER BY last_at DESC))[1]) FROM zuse_rust_computer_comparisons WHERE last_at>=$1 AND verdict<>'same' GROUP BY verdict,legacy,controller,because ORDER BY verdict,count(*) DESC")
            .bind(since).fetch_all(&self.pool).await?;
        let differences = rows
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()
            .map_err(unreadable())?;
        Ok(Report {
            since,
            modes,
            operations,
            computers,
            agreed,
            differences,
        })
    }

    /// Drops what is older than its keeping time.
    pub async fn forget_old(&self, now: Millis) -> Result<(), ApiError> {
        const KEEP: Millis = 30 * 24 * 60 * 60 * 1000;
        for sql in [
            "DELETE FROM zuse_rust_computer_comparisons WHERE last_at<$1",
            "DELETE FROM zuse_rust_computer_steps WHERE finished_at<$1",
        ] {
            sqlx::query(sql)
                .bind(now - KEEP)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
}
