//! Upload admission, commit, and expired-object cleanup.
use super::*;
use futures::{StreamExt as _, TryStreamExt as _};
use std::time::Instant;

pub(crate) struct UploadClock {
    sampled_at: i64,
    started: Instant,
}

impl From<i64> for UploadClock {
    fn from(sampled_at: i64) -> Self {
        Self {
            sampled_at,
            started: Instant::now(),
        }
    }
}

impl UploadClock {
    fn now(&self) -> i64 {
        self.sampled_at
            .saturating_add(self.started.elapsed().as_millis() as i64)
    }

    fn before(&self, deadline: i64) -> Result<i64, ApiError> {
        let now = self.now();
        if now >= deadline {
            return Err(ApiError::conflict("drive_upload_expired"));
        }
        Ok(now)
    }
}

impl Drive<'_> {
    /// Begin, or repeat, an upload: its object, part key and signed PUT links.
    pub async fn start_upload(
        &self,
        access: &Access,
        request: wire::StartUpload,
        now: i64,
    ) -> Result<wire::Upload, ApiError> {
        let clock = UploadClock::from(now);
        let mut tx = self.pool.begin().await?;
        let upload = self
            .start_upload_tx(&mut tx, access, request, clock)
            .await?;
        tx.commit().await?;
        Ok(upload)
    }

    async fn upload_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        id: &str,
    ) -> Result<Option<UploadRow>, ApiError> {
        Ok(
            sqlx::query_as::<_, UploadColumns>(&format!("{UPLOAD} FOR UPDATE"))
                .bind(&access.owner_id)
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?
                .map(UploadRow::from),
        )
    }

    pub(crate) async fn start_upload_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        request: wire::StartUpload,
        clock: impl Into<UploadClock>,
    ) -> Result<wire::Upload, ApiError> {
        let clock = clock.into();
        if !valid_id(&request.upload_id)
            || !valid_name(&request.name)
            || request.size_bytes > wire::MAX_BYTES
            || request.item_id.is_some() != request.expected_version.is_some()
        {
            return Err(invalid());
        }
        self.admit_personal_tx(tx, access).await?;
        let mut existing = self.upload_tx(tx, access, &request.upload_id).await?;
        if existing.is_none() {
            // Only new-slot admission holds the quota lock. An existing retry
            // can wait on its upload row without blocking unrelated starts.
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!("drive-uploads:{}", access.owner_id))
                .execute(&mut **tx)
                .await?;
            existing = self.upload_tx(tx, access, &request.upload_id).await?;
        }
        let (object, key, expires_at) = match existing {
            Some(upload) => {
                if upload.created_by != access.actor.account_id {
                    return Err(missing());
                }
                clock.before(upload.expires_at)?;
                if upload.committed_version.is_some() {
                    return Err(ApiError::conflict("drive_upload_committed"));
                }
                if upload.size_bytes as usize != request.size_bytes
                    || upload.name != request.name
                    || upload.parent_id != request.parent_id
                    || upload.expected_version != request.expected_version.map(|v| v as i64)
                    || request
                        .item_id
                        .as_ref()
                        .is_some_and(|id| id != &upload.item_id)
                {
                    return Err(ApiError::conflict("drive_upload_changed"));
                }
                if upload.expected_version.is_some() {
                    self.authorized(tx, access, &upload.item_id, true).await?;
                } else {
                    self.require_folder(tx, access, upload.parent_id.as_deref())
                        .await?;
                }
                let key = self.open_key(&access.owner_id, &upload)?;
                (upload.object_id, key, upload.expires_at)
            }
            None => {
                let item = match &request.item_id {
                    Some(item) => {
                        let (chain, _) = self.authorized(tx, access, item, true).await?;
                        if chain[0].kind != "file" || chain[0].parent_id != request.parent_id {
                            return Err(invalid());
                        }
                        item.clone()
                    }
                    None => {
                        self.require_folder(tx, access, request.parent_id.as_deref())
                            .await?;
                        new_id()
                    }
                };
                let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_drive_uploads WHERE owner_id=$1 AND committed_version IS NULL")
                    .bind(&access.owner_id)
                    .fetch_one(&mut **tx)
                    .await?;
                if pending >= MAX_PENDING_UPLOADS {
                    return Err(ApiError::conflict("drive_upload_limit"));
                }
                let object = new_id();
                let mut fresh = zeroize::Zeroizing::new([0u8; 32]);
                aes_gcm::aead::rand_core::RngCore::fill_bytes(
                    &mut aes_gcm::aead::OsRng,
                    fresh.as_mut(),
                );
                let key = cipher::encode_key(&fresh);
                let sealed = self
                    .master
                    .seal_api(&key_context(&access.owner_id, &object), &key)
                    .map_err(|_| failed())?;
                let expires_at = clock.sampled_at.saturating_add(UPLOAD_EXPIRES_MS);
                sqlx::query("INSERT INTO zuse_drive_uploads(owner_id,upload_id,object_id,item_id,parent_id,name,size_bytes,expected_version,sealed_key,created_by,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)")
                    .bind(&access.owner_id)
                    .bind(&request.upload_id)
                    .bind(&object)
                    .bind(&item)
                    .bind(&request.parent_id)
                    .bind(&request.name)
                    .bind(request.size_bytes as i64)
                    .bind(request.expected_version.map(|v| v as i64))
                    .bind(sealed)
                    .bind(&access.actor.account_id)
                    .bind(expires_at)
                    .execute(&mut **tx)
                    .await?;
                (object, key, expires_at)
            }
        };
        let now = clock.before(expires_at)?;
        let parts = (0..parts::part_count(request.size_bytes))
            .map(|seq| {
                let length = parts::part_len(request.size_bytes, seq) + parts::PART_TAG_BYTES;
                Ok(parts::PartLink {
                    seq,
                    url: self.objects.presign(
                        Presign::Put { length },
                        &self.part_key(&access.owner_id, &object, seq),
                        now.min(expires_at - i64::from(parts::LINK_EXPIRES_SECS) * 1000),
                    )?,
                })
            })
            .collect::<Result<_, ApiError>>()?;
        clock.before(expires_at)?;
        Ok(wire::Upload {
            upload_id: request.upload_id,
            object_id: object,
            key,
            parts,
            expires_at: expires_at.min(now + i64::from(parts::LINK_EXPIRES_SECS) * 1000),
        })
    }

    fn open_key(&self, owner: &str, upload: &UploadRow) -> Result<String, ApiError> {
        let plain = self
            .master
            .open_api(&key_context(owner, &upload.object_id), &upload.sealed_key)
            .map_err(|_| failed())?;
        String::from_utf8(plain.to_vec()).map_err(|_| failed())
    }

    /// Publish an upload as the item's next version once every part is stored.
    /// Repeating a commit returns the item.
    pub async fn commit_upload(
        &self,
        access: &Access,
        request: wire::Commit,
        now: i64,
    ) -> Result<wire::Item, ApiError> {
        let clock = UploadClock::from(now);
        let mut tx = self.pool.begin().await?;
        let result = self
            .commit_upload_tx(&mut tx, access, request, clock)
            .await?;
        tx.commit().await?;
        Ok(result)
    }

    pub(crate) async fn commit_upload_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        access: &Access,
        request: wire::Commit,
        clock: impl Into<UploadClock>,
    ) -> Result<wire::Item, ApiError> {
        let clock = clock.into();
        let sha_ok = request.sha256.len() == 43
            && request
                .sha256
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
        if !valid_id(&request.upload_id) || !sha_ok {
            return Err(invalid());
        }
        self.lock_tree_tx(tx, access).await?;
        let upload: UploadRow = sqlx::query_as::<_, UploadColumns>(&format!("{UPLOAD} FOR UPDATE"))
            .bind(&access.owner_id)
            .bind(&request.upload_id)
            .fetch_optional(&mut **tx)
            .await?
            .map(UploadRow::from)
            .ok_or_else(|| ApiError::not_found("drive_upload_not_found"))?;
        if upload.created_by != access.actor.account_id {
            return Err(missing());
        }
        if upload.committed_version.is_some() {
            return self.read_in(tx, access, &upload.item_id).await;
        }
        clock.before(upload.expires_at)?;
        let size = upload.size_bytes as usize;
        let object = upload.object_id.as_str();
        let checks = futures::stream::iter(0..parts::part_count(size))
            .map(|seq| async move {
                let key = self.part_key(&access.owner_id, object, seq);
                let expected = (parts::part_len(size, seq) + parts::PART_TAG_BYTES) as u64;
                Ok::<_, ApiError>(self.objects.size(&key).await? == Some(expected))
            })
            .buffer_unordered(PARALLEL_CHECKS)
            .try_collect::<Vec<bool>>()
            .await?;
        if checks.contains(&false) {
            return Err(ApiError::conflict("drive_upload_incomplete"));
        }
        let now = clock.before(upload.expires_at)?;
        let version = match upload.expected_version {
            None => {
                self.require_folder(tx, access, upload.parent_id.as_deref())
                    .await?;
                let inserted = sqlx::query("INSERT INTO zuse_drive_items(owner_id,item_id,parent_id,name,kind,created_by,sharing,current_version,created_at,updated_at) VALUES($1,$2,$3,$4,'file',$5,$6,1,$7,$7) ON CONFLICT DO NOTHING")
                    .bind(&access.owner_id)
                    .bind(&upload.item_id)
                    .bind(&upload.parent_id)
                    .bind(&upload.name)
                    .bind(&access.actor.account_id)
                    .bind(Self::policy_for_new(access, upload.parent_id.as_deref()))
                    .bind(now)
                    .execute(&mut **tx)
                    .await?
                    .rows_affected();
                if inserted == 0 {
                    return Err(ApiError::conflict("drive_name_taken"));
                }
                1
            }
            Some(expected) => {
                self.authorized(tx, access, &upload.item_id, true).await?;
                let current: i64 = sqlx::query_scalar("SELECT current_version FROM zuse_drive_items WHERE owner_id=$1 AND item_id=$2 FOR UPDATE")
                    .bind(&access.owner_id)
                    .bind(&upload.item_id)
                    .fetch_one(&mut **tx)
                    .await?;
                if current != expected {
                    return Err(ApiError::conflict("drive_version_conflict"));
                }
                sqlx::query("UPDATE zuse_drive_items SET current_version=$3,updated_at=$4 WHERE owner_id=$1 AND item_id=$2")
                    .bind(&access.owner_id)
                    .bind(&upload.item_id)
                    .bind(current + 1)
                    .bind(now)
                    .execute(&mut **tx)
                    .await?;
                current + 1
            }
        };
        sqlx::query("INSERT INTO zuse_drive_versions(owner_id,item_id,version,object_id,size_bytes,sha256,sealed_key,created_by,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(&access.owner_id)
            .bind(&upload.item_id)
            .bind(version)
            .bind(&upload.object_id)
            .bind(upload.size_bytes)
            .bind(&request.sha256)
            .bind(&upload.sealed_key)
            .bind(&access.actor.account_id)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        sqlx::query(
            "UPDATE zuse_drive_uploads SET committed_version=$3 WHERE owner_id=$1 AND upload_id=$2",
        )
        .bind(&access.owner_id)
        .bind(&request.upload_id)
        .bind(version)
        .execute(&mut **tx)
        .await?;
        let item = self.read_in(tx, access, &upload.item_id).await?;
        clock.before(upload.expires_at)?;
        Ok(item)
    }

    /// Purge the parts of expired uncommitted uploads, a bounded batch at a
    /// time. Returns how many were removed.
    pub async fn sweep_uploads(&self, now: i64) -> Result<usize, ApiError> {
        let mut removed = 0;
        for slot in 0..32 {
            let mut tx = self.pool.begin().await?;
            // Alternate new work with due confirmations, borrowing unused slots.
            let expired: Option<(String, String, String)> = sqlx::query_as("SELECT owner_id,upload_id,object_id FROM zuse_drive_uploads WHERE committed_version IS NULL AND expires_at<$1 AND (purge_attempt_at IS NULL OR purge_attempt_at<$1-60000) ORDER BY ((purge_attempt_at IS NULL) = $2) DESC,purge_attempt_at,expires_at LIMIT 1 FOR UPDATE SKIP LOCKED")
                .bind(now).bind(slot % 2 == 0).fetch_optional(&mut *tx).await?;
            let Some((owner, upload, object)) = expired else {
                break;
            };
            // Holding this row lock fences commit before any object is removed.
            // Expiry itself is a durable state that commit refuses.
            let purged = self
                .objects
                .purge_prefix(&self.object_prefix(&owner, &object))
                .await;
            if let Err(error) = &purged {
                tracing::warn!(code = error.code, "Drive upload object cleanup deferred");
            }
            if matches!(purged, Ok(true)) {
                removed += sqlx::query(
                    "DELETE FROM zuse_drive_uploads WHERE owner_id=$1 AND upload_id=$2",
                )
                .bind(&owner)
                .bind(&upload)
                .execute(&mut *tx)
                .await?
                .rows_affected() as usize;
            } else {
                sqlx::query("UPDATE zuse_drive_uploads SET purge_attempt_at=$3 WHERE owner_id=$1 AND upload_id=$2")
                    .bind(&owner).bind(&upload).bind(now).execute(&mut *tx).await?;
            }
            tx.commit().await?;
        }
        Ok(removed)
    }
}
