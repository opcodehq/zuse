//! Which computers this module looks at, and what it has found so far.
use super::*;

/// The word over every computer. It is in the database, so that all processes
/// follow the same one, also while a deploy replaces them. It only takes away.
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
    pub fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::On => "on",
        }
    }
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Off, Self::Shadow, Self::On]
            .into_iter()
            .find(|switch| switch.word() == word)
    }
    /// Nothing stored, or a word this version does not know, means off.
    fn stored(word: Option<&str>) -> Self {
        let known = word.map_or(Some(Self::Off), Self::parse);
        if Self::newly_unknown(word.filter(|_| known.is_none())) {
            tracing::error!(word, "Unknown computer controller switch: it is off");
        }
        known.unwrap_or(Self::Off)
    }
    /// Several loops read the switch every few seconds; one line says it.
    fn newly_unknown(word: Option<&str>) -> bool {
        static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        another(&mut last, word)
    }
}

/// Whether `word` is there and is not the one of the last time.
pub(super) fn another(last: &mut Option<String>, word: Option<&str>) -> bool {
    let new = word.is_some() && word != last.as_deref();
    *last = word.map(str::to_owned);
    new
}

/// What came of one look at the rollout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub moved: u64,
    /// Somebody else holds their rows; they change in the next round.
    pub busy: u64,
    /// Left as they are, with why.
    pub failed: Vec<(String, &'static str)>,
}
enum One {
    Moved,
    Busy,
    AsWanted,
}

/// The mode the rollout asks for, for each workspace of `w` (`$1`: what
/// 'shadow' becomes, `$2`: what 'controller' becomes, `$3`: the capability).
/// Only a computer whose supervisor speaks the controller's contract is run by
/// it; the others are compared. A restore takes the enrollment away until the
/// new machine's runtime answers: until then nothing is known, and whoever
/// runs it goes on.
const ASKED: &str = "SELECT w.workspace_id,COALESCE((SELECT r.mode FROM zuse_rust_computer_rollout r WHERE (r.scope='workspace' AND r.scope_id=w.workspace_id) OR (r.scope='account' AND r.scope_id=w.account_id) OR r.scope='all' ORDER BY CASE r.scope WHEN 'workspace' THEN 0 WHEN 'account' THEN 1 ELSE 2 END LIMIT 1),'legacy') AS mode,CASE WHEN w.request_config#>>'{rustStorageEnrollment,phase}'='committed' THEN COALESCE(w.request_config#>'{rustStorageEnrollment,capabilities}' @> $3::jsonb,false) ELSE w.request_config->'rustComputerController' IS NOT NULL END AS speaks FROM api_cloud_workspaces w WHERE w.state<>'deleted'";
/// The computers of `asked` that are not in that mode.
const WANTED: &str = "wanted AS (SELECT workspace_id,CASE mode WHEN 'shadow' THEN $1 WHEN 'controller' THEN CASE WHEN speaks OR $2<>'controller' THEN $2 ELSE 'shadow' END ELSE 'legacy' END AS mode FROM asked) SELECT w.workspace_id,n.mode,w.request_config->>'runtimeGeneration' FROM api_cloud_workspaces w JOIN wanted n USING(workspace_id) LEFT JOIN zuse_rust_computers h USING(workspace_id) WHERE (CASE WHEN h.workspace_id IS NULL THEN n.mode<>'legacy' ELSE h.mode<>n.mode END OR (n.mode='controller')<>(w.request_config->'rustComputerController' IS NOT NULL))";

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
    /// `off`, `shadow` or `on`, over every mode below.
    pub switch: String,
    /// Computers per mode now.
    pub modes: Vec<(String, i64)>,
    /// Asked to be run by the controller, and still on a base whose
    /// supervisor does not speak its contract.
    pub waiting_for_new_base: i64,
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

    /// The word over every computer, for all processes.
    pub async fn switch(&self) -> Result<Switch, ApiError> {
        let word: Option<String> =
            sqlx::query_scalar("SELECT value FROM zuse_rust_computer_switch")
                .fetch_optional(&self.pool)
                .await?;
        Ok(Switch::stored(word.as_deref()))
    }
    /// Changes it. From then on no worker takes a computer the new word does
    /// not allow; [`Self::apply_rollout`] gives them back.
    pub async fn set_switch(&self, switch: Switch, now: Millis) -> Result<(), ApiError> {
        sqlx::query("INSERT INTO zuse_rust_computer_switch(value,updated_at) VALUES($1,$2) ON CONFLICT(singleton) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at")
            .bind(switch.word()).bind(now).execute(&self.pool).await?;
        Ok(())
    }

    /// Changes the switch and, for `off` and `shadow`, gives the computers back
    /// at once. Returns the ones the controller still has, and how many moved.
    pub async fn throw_switch(
        &self,
        switch: Switch,
        clock: fn() -> Millis,
        within: std::time::Duration,
    ) -> Result<(Vec<String>, u64), ApiError> {
        self.set_switch(switch, clock()).await?;
        if switch == Switch::On {
            return Ok((self.held().await?, 0));
        }
        let until = std::time::Instant::now() + within;
        let mut moved = 0;
        loop {
            moved += self.apply_rollout(clock()).await?.moved;
            moved += self.clear_stray_markers().await?;
            let held = self.held().await?;
            if held.is_empty() || std::time::Instant::now() >= until {
                return Ok((held, moved));
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }

    /// Brings the computers to the mode that is asked for, each in its own
    /// transaction: one that cannot be changed holds up none of the others.
    /// Makes the ones whose workspace changed due.
    ///
    /// Off, and with nobody asked for, it reads no workspace at all.
    pub async fn apply_rollout(&self, now: Millis) -> Result<Moved, ApiError> {
        const PAGE: i64 = 200;
        let switch = self.switch().await?;
        let mut done = Moved::default();
        let mut after = String::new();
        loop {
            let page: Vec<String> = if switch == Switch::Off {
                sqlx::query_scalar("SELECT workspace_id FROM zuse_rust_computers WHERE mode<>'legacy' AND workspace_id>$1 ORDER BY workspace_id LIMIT $2")
                    .bind(&after).bind(PAGE).fetch_all(&self.pool).await?
            } else {
                let any: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_computer_rollout) OR EXISTS(SELECT 1 FROM zuse_rust_computers WHERE mode<>'legacy')")
                    .fetch_one(&self.pool).await?;
                if !any {
                    return Ok(done);
                }
                let (shadow, controller) = Self::allowed(switch);
                let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(&format!(
                    "WITH asked AS ({ASKED}), {WANTED} AND w.workspace_id>$4 ORDER BY w.workspace_id LIMIT $5"
                ))
                .bind(shadow).bind(controller).bind(Self::contract())
                .bind(&after).bind(PAGE).fetch_all(&self.pool).await?;
                rows.into_iter().map(|(id, ..)| id).collect()
            };
            for id in &page {
                match self.move_one(id, switch, now).await {
                    Ok(One::Moved) => done.moved += 1,
                    Ok(One::Busy) => done.busy += 1,
                    Ok(One::AsWanted) => {}
                    Err(error) => done.failed.push((id.clone(), error.code)),
                }
            }
            match page.last() {
                Some(last) if page.len() as i64 == PAGE => after.clone_from(last),
                _ => break,
            }
        }
        if switch != Switch::Off {
            sqlx::query("UPDATE zuse_rust_computers c SET due_at=LEAST(c.due_at,$1) FROM api_cloud_workspaces w WHERE w.workspace_id=c.workspace_id AND c.mode<>'legacy' AND c.due_at>$1 AND c.source_revision IS DISTINCT FROM w.revision")
                .bind(now).execute(&self.pool).await?;
        }
        Ok(done)
    }
    /// What 'shadow' and 'controller' become under `switch`.
    fn allowed(switch: Switch) -> (&'static str, &'static str) {
        match switch {
            Switch::Off => ("legacy", "legacy"),
            Switch::Shadow => ("shadow", "shadow"),
            Switch::On => ("shadow", "controller"),
        }
    }
    fn contract() -> serde_json::Value {
        serde_json::json!([zuse_protocol::computer_control::CAPABILITY])
    }
    /// The marker and the mode change together: from its commit on exactly one
    /// side acts. A job the other one still holds is finished under its own
    /// lease first.
    async fn move_one(&self, id: &str, switch: Switch, now: Millis) -> Result<One, ApiError> {
        let mut tx = self.pool.begin().await?;
        // The workspace row is locked first, as everywhere.
        let held: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM api_cloud_workspaces WHERE workspace_id=$1 FOR UPDATE SKIP LOCKED",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if held.is_none() {
            let there: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM api_cloud_workspaces WHERE workspace_id=$1)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if there {
                return Ok(One::Busy);
            }
            tx.commit().await?;
            self.forget(id).await?;
            return Ok(One::Moved);
        }
        let (mode, generation) = if switch == Switch::Off {
            (Mode::Legacy.word().to_owned(), None)
        } else {
            let (shadow, controller) = Self::allowed(switch);
            let row: Option<(String, String, Option<String>)> = sqlx::query_as(&format!(
                "WITH asked AS ({ASKED} AND w.workspace_id=$4), {WANTED}"
            ))
            .bind(shadow)
            .bind(controller)
            .bind(Self::contract())
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((_, mode, generation)) = row else {
                return Ok(One::AsWanted);
            };
            (mode, generation)
        };
        // Going back asks nothing of the computer's rows, so it always works.
        // What the other mode remembered says nothing about this one.
        if mode == Mode::Legacy.word() {
            sqlx::query("UPDATE zuse_rust_computers SET mode='legacy',due_at=$2,observed='{}',step=NULL,failure=NULL,epoch=epoch+1,lease_token=NULL,lease_expires_at=NULL,updated_at=GREATEST(updated_at+1,$2) WHERE workspace_id=$1")
                .bind(id).bind(now).execute(&mut *tx).await?;
        } else {
            let generation = generation
                .map_or(Ok(1), |text| text.parse::<i64>())
                .ok()
                .filter(|generation| *generation >= 1)
                .ok_or_else(|| ApiError::conflict("computer_generation_invalid"))?;
            sqlx::query("INSERT INTO zuse_rust_computers AS c(workspace_id,generation,mode,desired_presence,desired_reason,due_at,created_at,updated_at) VALUES($1,$2,$3,'asleep','rollout',$4,$4,$4) ON CONFLICT(workspace_id) DO UPDATE SET mode=excluded.mode,due_at=excluded.due_at,observed=CASE WHEN c.mode=excluded.mode THEN c.observed ELSE '{}'::jsonb END,step=CASE WHEN c.mode=excluded.mode THEN c.step END,failure=CASE WHEN c.mode=excluded.mode THEN c.failure END,epoch=c.epoch+1,lease_token=NULL,lease_expires_at=NULL,updated_at=GREATEST(c.updated_at+1,excluded.updated_at)")
                .bind(id).bind(generation).bind(&mode).bind(now).execute(&mut *tx).await?;
        }
        if mode == Mode::Controller.word() {
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,ARRAY[$2],'true'),revision=revision+1 WHERE workspace_id=$1")
        } else {
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config-$2,revision=revision+1 WHERE workspace_id=$1 AND request_config ? $2")
        }
        .bind(id).bind(MARKER).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(One::Moved)
    }
    /// Computers the controller still has, for a kill switch that says when it
    /// is done: by their record, or by a marker that is left without one.
    pub async fn held(&self) -> Result<Vec<String>, ApiError> {
        Ok(sqlx::query_scalar("SELECT workspace_id FROM zuse_rust_computers WHERE mode='controller' UNION SELECT workspace_id FROM api_cloud_workspaces WHERE request_config ? $1 ORDER BY 1")
            .bind(MARKER).fetch_all(&self.pool).await?)
    }
    /// Takes markers away that no record explains. With one, neither side
    /// would run the computer. Reads every workspace: not for a loop.
    pub async fn clear_stray_markers(&self) -> Result<u64, ApiError> {
        Ok(sqlx::query("UPDATE api_cloud_workspaces w SET request_config=w.request_config-$1,revision=revision+1 WHERE w.request_config ? $1 AND NOT EXISTS(SELECT 1 FROM zuse_rust_computers c WHERE c.workspace_id=w.workspace_id AND c.mode='controller')")
            .bind(MARKER).execute(&self.pool).await?.rows_affected())
    }
    /// Drops the record of a computer whose workspace is gone.
    pub(super) async fn forget(&self, id: &str) -> Result<(), ApiError> {
        sqlx::query("DELETE FROM zuse_rust_computers c WHERE workspace_id=$1 AND NOT EXISTS(SELECT 1 FROM api_cloud_workspaces w WHERE w.workspace_id=c.workspace_id)")
            .bind(id).execute(&self.pool).await?;
        Ok(())
    }

    /// What was compared since `since`, differences first.
    pub async fn report(&self, since: Millis) -> Result<Report, ApiError> {
        let modes = sqlx::query_as(
            "SELECT mode,count(*) FROM zuse_rust_computers GROUP BY mode ORDER BY mode",
        )
        .fetch_all(&self.pool)
        .await?;
        let waiting_for_new_base = sqlx::query_scalar("SELECT count(*) FROM zuse_rust_computers c JOIN api_cloud_workspaces w USING(workspace_id) WHERE c.mode='shadow' AND 'controller'=(SELECT r.mode FROM zuse_rust_computer_rollout r WHERE (r.scope='workspace' AND r.scope_id=w.workspace_id) OR (r.scope='account' AND r.scope_id=w.account_id) OR r.scope='all' ORDER BY CASE r.scope WHEN 'workspace' THEN 0 WHEN 'account' THEN 1 ELSE 2 END LIMIT 1)")
            .fetch_one(&self.pool)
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
            switch: self.switch().await?.word().to_owned(),
            modes,
            waiting_for_new_base,
            operations,
            computers,
            agreed,
            differences,
        })
    }

    /// Hourly work of the worker. Off, it reads no workspace unless something
    /// of the controller is left: its tables are empty where it never ran, and
    /// a marker nobody explains can only come from the time around a change of
    /// the switch.
    pub(super) async fn tidy(&self, now: Millis) -> Result<(), ApiError> {
        const AFTER_A_CHANGE: Millis = 24 * 60 * 60 * 1000;
        let (kept, markers): (bool, bool) = sqlx::query_as("SELECT EXISTS(SELECT 1 FROM zuse_rust_computers) OR EXISTS(SELECT 1 FROM zuse_rust_computer_steps) OR EXISTS(SELECT 1 FROM zuse_rust_computer_comparisons),EXISTS(SELECT 1 FROM zuse_rust_computers WHERE mode<>'legacy') OR EXISTS(SELECT 1 FROM zuse_rust_computer_switch WHERE value IN ('shadow','on') OR updated_at>$1)")
            .bind(now - AFTER_A_CHANGE).fetch_one(&self.pool).await?;
        if kept {
            self.forget_old(now).await?;
        }
        if markers {
            let strays = self.clear_stray_markers().await?;
            if strays > 0 {
                tracing::error!(strays, "Computers had a controller marker without a record");
            }
        }
        Ok(())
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
        for table in [
            "zuse_rust_computers",
            "zuse_rust_computer_steps",
            "zuse_rust_computer_comparisons",
        ] {
            sqlx::query(&format!("DELETE FROM {table} c WHERE NOT EXISTS(SELECT 1 FROM api_cloud_workspaces w WHERE w.workspace_id=c.workspace_id)"))
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
}
