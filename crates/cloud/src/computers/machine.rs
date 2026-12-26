//! Account machine recipes. Writes use optimistic revisions like project
//! environments; an empty recipe means the account starts from the shared base.
use super::*;
use crate::project_caches::user_images::HAS_REPOSITORIES;
use std::sync::Arc;

fn digest(recipe: &MachineRecipe) -> Result<String, ApiError> {
    let bytes =
        serde_json::to_vec(recipe).map_err(|_| ApiError::bad_request("invalid_machine_recipe"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// The latest recipe's instructions, skills and files for a task computer's
/// bootstrap, or `None` when there is nothing to apply. Reads in the caller's
/// transaction and never fails it: a missing table (an API ahead of its
/// migration) or an unreadable record just means no delivery.
///
/// In a workspace, `creator` is the membership that started the chat: its
/// personal skills and instructions are merged over the workspace's
/// (personal wins). They are read the same way and never fail the caller.
pub(crate) async fn delivery(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    creator: Option<&str>,
) -> Result<Option<MachineDelivery>, ApiError> {
    let workspace = shared_delivery(&mut *connection, owner).await?;
    let Some(creator) = creator else {
        return Ok(workspace);
    };
    let Some(personal) = personal_machine(&mut *connection, owner, creator).await? else {
        return Ok(workspace);
    };
    let merged = merge_personal_delivery(workspace.clone(), &personal);
    if let Some(Err(code)) = merged.as_ref().map(MachineDelivery::validate) {
        tracing::warn!(
            code,
            "Personal machine settings not deliverable; workspace only"
        );
        return Ok(workspace);
    }
    Ok(merged)
}

/// A member's latest personal skills and instructions, if any.
pub(crate) async fn personal_machine(
    connection: &mut sqlx::PgConnection,
    owner: &str,
    member: &str,
) -> Result<Option<PersonalMachine>, ApiError> {
    let ready: bool = crate::db::schema::present_in(
        &mut *connection,
        "SELECT to_regclass('zuse_workspace_personal_machine') IS NOT NULL",
    )
    .await?;
    if !ready {
        return Ok(None);
    }
    let row: Option<(i64, Value, i64)> = sqlx::query_as(
        "SELECT revision,recipe,created_at FROM zuse_workspace_personal_machine WHERE owner_id=$1 AND membership_id=$2 ORDER BY revision DESC LIMIT 1",
    )
    .bind(owner)
    .bind(member)
    .fetch_optional(&mut *connection)
    .await?;
    let Some((revision, recipe, created_at)) = row else {
        return Ok(None);
    };
    let Ok(recipe) = serde_json::from_value::<MachineRecipe>(recipe) else {
        tracing::warn!(revision, "Personal machine settings unreadable");
        return Ok(None);
    };
    Ok(Some(PersonalMachine {
        revision,
        instructions: recipe.instructions,
        skills: recipe.skills,
        created_at,
    }))
}

async fn shared_delivery(
    connection: &mut sqlx::PgConnection,
    owner: &str,
) -> Result<Option<MachineDelivery>, ApiError> {
    let ready: bool = crate::db::schema::present_in(
        &mut *connection,
        "SELECT to_regclass('cloud_machine_versions') IS NOT NULL",
    )
    .await?;
    if !ready {
        return Ok(None);
    }
    let row: Option<(i64, Value)> = sqlx::query_as(
        "SELECT revision,recipe FROM cloud_machine_versions WHERE owner_id=$1 ORDER BY revision DESC LIMIT 1",
    )
    .bind(owner)
    .fetch_optional(&mut *connection)
    .await?;
    let Some((revision, recipe)) = row else {
        return Ok(None);
    };
    let Ok(recipe) = serde_json::from_value::<MachineRecipe>(recipe) else {
        tracing::warn!(revision, "Machine recipe unreadable; nothing delivered");
        return Ok(None);
    };
    let delivery = recipe.delivery(revision);
    if let Some(Err(code)) = delivery.as_ref().map(MachineDelivery::validate) {
        tracing::warn!(revision, code, "Machine recipe not deliverable");
        return Ok(None);
    }
    Ok(delivery)
}

impl ComputerControl {
    pub async fn save_machine_scoped(
        &self,
        access: &crate::access::Access,
        request: SaveMachine,
        now: i64,
    ) -> Result<MachineVersion, ApiError> {
        if request.scope == MachineScope::Personal {
            return self.save_personal_machine(access, request, now).await;
        }
        access.require_environment_editor()?;
        let actor = access
            .command_principal()
            .map(|principal| serde_json::json!(principal));
        self.save_machine_as(
            &access.owner_id,
            &access.actor.account_id,
            actor,
            request,
            now,
        )
        .await
    }
    /// A workspace member's own skills and instructions. Versioned per
    /// membership; only instructions and skills are allowed.
    async fn save_personal_machine(
        &self,
        access: &crate::access::Access,
        request: SaveMachine,
        now: i64,
    ) -> Result<MachineVersion, ApiError> {
        let owner = access.owner_id.as_str();
        let member = access
            .personal_membership()?
            .ok_or_else(|| ApiError::bad_request("personal_machine_requires_workspace"))?;
        if !self.accounts.contains(owner) {
            return Err(ApiError::forbidden("cloud_environment_writes_disabled"));
        }
        if request.restore_revision.is_some() {
            return Err(ApiError::bad_request("invalid_machine_revision"));
        }
        request
            .recipe
            .validate_personal()
            .map_err(ApiError::bad_request)?;
        if request.expected_revision < 0 || request.expected_revision == i64::MAX {
            return Err(ApiError::bad_request("invalid_machine_revision"));
        }
        let mut tx = self.pool.begin().await?;
        let ready: bool = crate::db::schema::present_in(
            &mut *tx,
            "SELECT to_regclass('zuse_workspace_personal_machine') IS NOT NULL",
        )
        .await?;
        if !ready {
            return Err(ApiError::unavailable("personal_machine_unavailable"));
        }
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("personal-machine:{owner}:{member}"))
            .execute(&mut *tx)
            .await?;
        let current: Option<i64> = sqlx::query_scalar(
            "SELECT max(revision) FROM zuse_workspace_personal_machine WHERE owner_id=$1 AND membership_id=$2",
        )
        .bind(owner)
        .bind(member)
        .fetch_one(&mut *tx)
        .await?;
        if current.unwrap_or(0) != request.expected_revision {
            return Err(ApiError::conflict("machine_revision_changed"));
        }
        let recipe = MachineRecipe {
            instructions: request.recipe.instructions,
            skills: request.recipe.skills,
            ..Default::default()
        };
        let value = serde_json::to_value(&recipe)
            .map_err(|_| ApiError::bad_request("invalid_machine_recipe"))?;
        sqlx::query("INSERT INTO zuse_workspace_personal_machine(owner_id,membership_id,user_id,revision,recipe,created_at) VALUES($1,$2,$3,$4,$5,$6)")
            .bind(owner).bind(member).bind(&access.actor.account_id).bind(request.expected_revision + 1).bind(value).bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        // The caller re-reads the whole machine view.
        Ok(MachineVersion {
            revision: 0,
            recipe: MachineRecipe::default(),
            created_at: now,
            image_state: "none".into(),
            image_error: None,
            image: None,
            last_good_image: None,
            can_edit: false,
            history: vec![],
            personal: None,
        })
    }
    pub(crate) async fn save_machine_as(
        &self,
        owner: &str,
        actor: &str,
        actor_metadata: Option<Value>,
        mut request: SaveMachine,
        now: i64,
    ) -> Result<MachineVersion, ApiError> {
        if !self.accounts.contains(owner) {
            return Err(ApiError::forbidden("cloud_environment_writes_disabled"));
        }
        if request.expected_revision < 0 || request.expected_revision == i64::MAX {
            return Err(ApiError::bad_request("invalid_machine_revision"));
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("machine:{owner}"))
            .execute(&mut *tx)
            .await?;
        let current: Option<i64> = sqlx::query_scalar(
            "SELECT max(revision) FROM cloud_machine_versions WHERE owner_id=$1",
        )
        .bind(owner)
        .fetch_one(&mut *tx)
        .await?;
        if current.unwrap_or(0) != request.expected_revision {
            return Err(ApiError::conflict("machine_revision_changed"));
        }
        // Rollback: the stored recipe of an earlier version becomes a new
        // version, so history is never rewritten.
        let mut actor_metadata = actor_metadata;
        if let Some(restore) = request.restore_revision {
            if restore < 1 || restore >= request.expected_revision {
                return Err(ApiError::bad_request("invalid_machine_revision"));
            }
            let stored: Option<Value> = sqlx::query_scalar(
                "SELECT recipe FROM cloud_machine_versions WHERE owner_id=$1 AND revision=$2",
            )
            .bind(owner)
            .bind(restore)
            .fetch_optional(&mut *tx)
            .await?;
            request.recipe = stored
                .and_then(|v| serde_json::from_value(v).ok())
                .ok_or_else(|| ApiError::not_found("machine_revision_not_found"))?;
            let metadata = actor_metadata.get_or_insert_with(|| serde_json::json!({}));
            metadata["restoredFrom"] = serde_json::json!(restore);
        }
        request.recipe.validate().map_err(ApiError::bad_request)?;
        let digest = digest(&request.recipe)?;
        let revision = request.expected_revision + 1;
        let recipe = serde_json::to_value(&request.recipe)
            .map_err(|_| ApiError::bad_request("invalid_machine_recipe"))?;
        let previous: Option<Value> = sqlx::query_scalar(
            "SELECT recipe FROM cloud_machine_versions WHERE owner_id=$1 AND revision=$2",
        )
        .bind(owner)
        .bind(request.expected_revision)
        .fetch_optional(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO cloud_machine_versions(owner_id,revision,actor_id,actor,recipe,digest,created_at) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(owner).bind(revision).bind(actor).bind(actor_metadata).bind(&recipe).bind(&digest).bind(now)
            .execute(&mut *tx)
            .await?;
        // Only the setup script is in the image: an instructions-only edit
        // queues nothing. Removing the script supersedes a waiting build.
        // An account with repositories gets an image without a script too:
        // the first save (no previous version) queues it.
        use crate::project_caches::user_images::{has_repositories_tx, image_digest_for, worker};
        let repositories = has_repositories_tx(&mut tx, owner).await?;
        let before = previous
            .and_then(|v| serde_json::from_value::<MachineRecipe>(v).ok())
            .and_then(|r| image_digest_for(&r, repositories));
        let after = image_digest_for(&request.recipe, repositories);
        if before != after && worker::schema_ready_tx(&mut tx).await? {
            worker::enqueue_tx(
                &mut tx,
                owner,
                "recipe",
                now + worker::SAVE_DEBOUNCE_MS,
                now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(MachineVersion {
            revision,
            image_state: if after.is_none() {
                "none".into()
            } else {
                "queued".into()
            },
            image_error: None,
            image: None,
            last_good_image: None,
            recipe: request.recipe,
            created_at: now,
            can_edit: true,
            history: vec![],
            personal: None,
        })
    }
}

/// Owner-facing view of one `cloud_machine_images` row.
const IMAGE_FIELDS: [&str; 12] = [
    "base_release_id",
    "built_at",
    "error_code",
    "log_excerpt",
    "phase",
    "reason",
    "recipe_digest",
    "recipe_revision",
    "repositories",
    "started_at",
    "state",
    "updated_at",
];

/// A build as its owner sees it, from [`IMAGE_FIELDS`] of its row.
fn image_build(row: &Value) -> MachineImageBuild {
    let state = match row["state"].as_str() {
        Some("cleaning" | "failed") => "failed",
        Some(other) => other,
        None => "queued",
    };
    MachineImageBuild {
        state: state.into(),
        phase: (state == "building")
            .then(|| row["phase"].as_str().map(str::to_owned))
            .flatten(),
        reason: row["reason"].as_str().unwrap_or_default().into(),
        recipe_revision: row["recipe_revision"].as_i64().unwrap_or_default(),
        base_release_id: row["base_release_id"].as_str().map(str::to_owned),
        built_at: row["built_at"].as_i64(),
        started_at: row["started_at"].as_i64(),
        error: row["error_code"].as_str().map(str::to_owned),
        log_excerpt: (state == "failed")
            .then(|| row["log_excerpt"].as_str().map(str::to_owned))
            .flatten(),
        updated_at: row["updated_at"].as_i64().unwrap_or_default(),
        repositories: image_repositories(row),
    }
}

/// What a finished build recorded about repositories, for the owner.
fn image_repositories(row: &Value) -> Vec<zuse_protocol::cloud_computers::MachineImageRepository> {
    use zuse_protocol::cloud_computers::MachineImageRepository;
    let Ok(recorded) = serde_json::from_value::<
        crate::project_caches::user_images::repositories::ImageRepositories,
    >(row["repositories"].clone()) else {
        return vec![];
    };
    recorded
        .baked
        .into_iter()
        .map(|r| MachineImageRepository {
            repository_identity: r.repository_identity,
            state: "baked".into(),
            commit: Some(r.commit),
            reason: None,
        })
        .chain(
            recorded
                .skipped
                .into_iter()
                .map(|r| MachineImageRepository {
                    repository_identity: r.repository_identity,
                    state: "skipped".into(),
                    commit: None,
                    reason: Some(r.reason),
                }),
        )
        .collect()
}

/// Saved versions shown in the history list, newest first.
const HISTORY_LIMIT: i64 = 30;

/// What everybody in an account sees of its base computer.
pub(crate) struct SharedMachine {
    stamp: String,
    version: MachineVersion,
    /// Who saved each version, and the version.
    history: Vec<(String, MachineHistoryEntry)>,
}

impl Store {
    /// The machine view for the caller: the shared recipe and its image,
    /// whether the caller may edit it, its version history and, in a
    /// workspace, the caller's own skills and instructions.
    pub async fn machine_for(
        &self,
        access: &crate::access::Access,
    ) -> Result<MachineVersion, ApiError> {
        let shared = self.shared_machine(&access.owner_id).await?;
        let mut version = shared.version.clone();
        version.can_edit = access.can_edit_environment();
        version.history = shared
            .history
            .iter()
            .map(|(actor, entry)| MachineHistoryEntry {
                by_you: *actor == access.actor.account_id,
                ..entry.clone()
            })
            .collect();
        if let Some(member) = access.personal_membership().ok().flatten() {
            let mut connection = self.pool.acquire().await?;
            // Offered only once the optional table exists.
            if crate::db::schema::present_in(
                &mut connection,
                "SELECT to_regclass('zuse_workspace_personal_machine') IS NOT NULL",
            )
            .await?
            {
                version.personal = Some(
                    personal_machine(&mut connection, &access.owner_id, member)
                        .await?
                        .unwrap_or_default(),
                );
            }
        }
        Ok(version)
    }
    /// What everybody in `owner` sees. Read whole only when a version, an
    /// image or the included repositories changed: open apps ask for it often,
    /// and each saved version holds the whole recipe (EGRESS-6).
    async fn shared_machine(&self, owner: &str) -> Result<Arc<SharedMachine>, ApiError> {
        // Taken first, so a change during the read is seen by the next one. A
        // database without these tables has no stamp, and nothing is held.
        let stamp: Option<String> = sqlx::query_scalar(&format!("SELECT md5(concat_ws('|',(SELECT max(revision) FROM cloud_machine_versions WHERE owner_id=$1),(SELECT string_agg(image_id::text||':'||xmin::text||ctid::text,',' ORDER BY image_id) FROM cloud_machine_images WHERE owner_id=$1),({HAS_REPOSITORIES})::text))"))
            .bind(owner)
            .fetch_one(&self.pool)
            .await
            .ok();
        if let Some(held) = self.machines.get(owner)
            && Some(&held.stamp) == stamp.as_ref()
        {
            return Ok(held);
        }
        let version = self.machine(owner).await?;
        let rows: Vec<(i64, String, Option<Value>, Value, i64)> = sqlx::query_as(
            "SELECT revision,actor_id,actor,recipe,created_at FROM cloud_machine_versions WHERE owner_id=$1 ORDER BY revision DESC LIMIT $2",
        )
        .bind(owner)
        .bind(HISTORY_LIMIT)
        .fetch_all(&self.pool)
        .await?;
        let history = rows
            .into_iter()
            .map(|(revision, actor, metadata, recipe, created_at)| {
                let entry = MachineHistoryEntry {
                    revision,
                    created_at,
                    by_you: false,
                    restored_from: metadata.as_ref().and_then(|m| m["restoredFrom"].as_i64()),
                    summary: serde_json::from_value::<MachineRecipe>(recipe)
                        .map(|r| r.summary())
                        .unwrap_or_default(),
                };
                (actor, entry)
            })
            .collect();
        let read = Arc::new(SharedMachine {
            stamp: stamp.clone().unwrap_or_default(),
            version,
            history,
        });
        if stamp.is_some() {
            let bytes = serde_json::to_vec(&read.version).map_or(0, |v| v.len());
            self.machines.put(owner, read.clone(), bytes + 4096);
        }
        Ok(read)
    }
    pub async fn machine(&self, owner: &str) -> Result<MachineVersion, ApiError> {
        let row: Option<(i64, Value, i64)> = sqlx::query_as(
            "SELECT revision,recipe,created_at FROM cloud_machine_versions WHERE owner_id=$1 ORDER BY revision DESC LIMIT 1",
        )
        .bind(owner)
        .fetch_optional(&self.pool)
        .await?;
        let Some((revision, recipe, created_at)) = row else {
            return Ok(MachineVersion {
                revision: 0,
                recipe: MachineRecipe::default(),
                created_at: 0,
                image_state: "none".into(),
                image_error: None,
                image: None,
                last_good_image: None,
                can_edit: true,
                history: vec![],
                personal: None,
            });
        };
        let recipe: MachineRecipe = serde_json::from_value(recipe)
            .map_err(|_| ApiError::unavailable("machine_record_invalid"))?;
        let mut version = MachineVersion {
            revision,
            recipe,
            created_at,
            image_state: "none".into(),
            image_error: None,
            image: None,
            last_good_image: None,
            can_edit: true,
            history: vec![],
            personal: None,
        };
        // Only the setup script is built into an image.
        let mut tx = self.pool.begin().await?;
        let repositories =
            crate::project_caches::user_images::has_repositories_tx(&mut tx, owner).await?;
        let Some(current) =
            crate::project_caches::user_images::image_digest_for(&version.recipe, repositories)
        else {
            tx.commit().await?;
            return Ok(version);
        };
        version.image_state = "queued".into();
        if !crate::project_caches::user_images::worker::schema_ready_tx(&mut tx).await? {
            tx.commit().await?;
            return Ok(version);
        }
        // One image line per provider: take each provider's latest build and
        // show the one in progress, else a failure, else the newest. A build waiting because
        // its provider has no builder or no verified base here is not the
        // account's image status.
        let rows: Vec<Value> = sqlx::query_scalar(
            "SELECT (SELECT jsonb_object_agg(key,value) FROM jsonb_each(r.image) WHERE key=ANY($2)) FROM ((SELECT to_jsonb(i) FROM (SELECT DISTINCT ON (provider) * FROM cloud_machine_images WHERE owner_id=$1 AND state NOT IN('superseded','retiring','retired') AND NOT (state='queued' AND coalesce(error_code,'') IN('user_image_provider_unavailable','user_image_managed_base_unavailable','user_image_managed_base_invalid')) ORDER BY provider,created_at DESC,image_id DESC) i ORDER BY CASE WHEN i.state IN('building','cleaning') THEN 0 WHEN i.state='failed' THEN 1 ELSE 2 END,i.created_at DESC,i.image_id DESC LIMIT 1) UNION ALL (SELECT to_jsonb(i) FROM cloud_machine_images i WHERE owner_id=$1 AND state='ready' ORDER BY built_at DESC,image_id DESC LIMIT 1)) r(image)",
        )
        .bind(owner)
        .bind(IMAGE_FIELDS)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let latest = rows
            .iter()
            .find(|r| r["state"] != "ready" || r["recipe_digest"] == current.as_str())
            .or(rows.first());
        let good = rows.iter().find(|r| r["state"] == "ready");
        if let Some(latest) = latest {
            let mut build = image_build(latest);
            // A ready image of an older script: the current one is not built yet.
            if build.state == "ready" && latest["recipe_digest"] != current.as_str() {
                build = MachineImageBuild {
                    state: "queued".into(),
                    reason: "recipe".into(),
                    recipe_revision: revision,
                    ..Default::default()
                };
            }
            version.image_state = build.state.clone();
            version.image_error = build.error.clone().filter(|_| build.state == "failed");
            version.image = Some(build);
        }
        if let Some(good) = good
            && version.image_state != "ready"
        {
            version.last_good_image = Some(image_build(good));
        }
        Ok(version)
    }
    /// "Rebuild now": a fresh build of the current setup script on the
    /// newest verified base, even if an identical image is ready.
    pub async fn rebuild_machine_scoped(
        &self,
        access: &crate::access::Access,
        now: i64,
    ) -> Result<MachineVersion, ApiError> {
        let control = self
            .computers
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_environment_writes_disabled"))?;
        if !control.accounts.contains(&access.owner_id) {
            return Err(ApiError::forbidden("cloud_environment_writes_disabled"));
        }
        // The store's pool is read-only; writes go through the computers pool,
        // like saving the recipe does.
        let mut tx = control.pool.begin().await?;
        if !crate::project_caches::user_images::worker::schema_ready_tx(&mut tx).await? {
            return Err(ApiError::unavailable("machine_image_builder_unavailable"));
        }
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("machine:{}", access.owner_id))
            .execute(&mut *tx)
            .await?;
        // A build allocates billable builder and verifier machines.
        crate::billing::require_entitled_capacity(&mut tx, &access.owner_id, now).await?;
        if !crate::project_caches::user_images::worker::enqueue_tx(
            &mut tx,
            &access.owner_id,
            "manual",
            now,
            now,
        )
        .await?
        {
            return Err(ApiError::conflict("machine_setup_script_required"));
        }
        tx.commit().await?;
        self.machine_for(access).await
    }
    pub async fn save_machine_scoped(
        &self,
        access: &crate::access::Access,
        request: SaveMachine,
        now: i64,
    ) -> Result<MachineVersion, ApiError> {
        self.computers
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_environment_writes_disabled"))?
            .save_machine_scoped(access, request, now)
            .await?;
        self.machine_for(access).await
    }
}
