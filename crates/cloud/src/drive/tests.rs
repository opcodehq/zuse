//! Drive against real PostgreSQL in an isolated schema, with an in-memory
//! object store standing in for R2.
use super::*;
use crate::auth::{Membership, MembershipRole, Principal};
use base64::Engine as _;
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default)]
struct Memory(
    Mutex<BTreeMap<String, Vec<u8>>>,
    Mutex<std::collections::BTreeSet<String>>,
    Option<std::time::Duration>,
);
#[async_trait::async_trait]
impl Objects for Memory {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn size(&self, key: &str) -> Result<Option<u64>, ApiError> {
        if let Some(delay) = self.2 {
            tokio::time::sleep(delay).await;
        }
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(key)
            .map(|bytes| bytes.len() as u64))
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
        Ok(())
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, ApiError> {
        if self.1.lock().unwrap().contains(prefix) {
            return Err(failed());
        }
        let mut objects = self.0.lock().unwrap();
        let had_objects = objects.keys().any(|key| key.starts_with(prefix));
        objects.retain(|k, _| !k.starts_with(prefix));
        Ok(!had_objects)
    }
    fn presign(&self, request: Presign, key: &str, _now: i64) -> Result<String, ApiError> {
        Ok(match request {
            Presign::Get => format!("https://objects.test/{key}?get"),
            Presign::Put { length } => format!("https://objects.test/{key}?put={length}"),
        })
    }
}
impl Memory {
    /// What an app does with the signed links: seal and PUT every part.
    async fn upload(&self, upload: &wire::Upload, plain: &[u8]) {
        let key = cipher::key(&upload.key).unwrap();
        for link in &upload.parts {
            let start = link.seq * parts::PART_BYTES;
            let end = (start + parts::PART_BYTES).min(plain.len());
            let sealed = cipher::seal(
                &key,
                &upload.object_id,
                link.seq,
                plain.len(),
                &plain[start..end],
            );
            let object = link.url.trim_start_matches("https://objects.test/");
            let object = object.split_once('?').unwrap().0;
            self.put(object, &sealed).await.unwrap();
        }
    }
    /// What an app does with content links: GET and open every part.
    fn download(&self, content: &wire::Content) -> Vec<u8> {
        let key = cipher::key(&content.links.key).unwrap();
        let mut plain = vec![];
        for link in &content.links.parts {
            let object = link.url.trim_start_matches("https://objects.test/");
            let object = object.split_once('?').unwrap().0;
            let sealed = self.0.lock().unwrap().get(object).cloned().unwrap();
            plain.extend(
                cipher::open(
                    &key,
                    &content.object_id,
                    link.seq,
                    content.size_bytes as usize,
                    &sealed,
                )
                .unwrap(),
            );
        }
        plain
    }
}

fn member(account: &str, role: &str) -> Access {
    Access {
        actor: Principal {
            account_id: account.into(),
        },
        scope: crate::access::Scope::Organization {
            organization_id: "org".into(),
        },
        owner_id: "organization:org".into(),
        membership: Some(Membership {
            id: format!("m-{account}"),
            user_id: account.into(),
            organization_id: "org".into(),
            status: "active".into(),
            role: MembershipRole { slug: role.into() },
        }),
    }
}
fn personal(account: &str) -> Access {
    Access {
        actor: Principal {
            account_id: account.into(),
        },
        scope: crate::access::Scope::Personal,
        owner_id: account.into(),
        membership: None,
    }
}
fn sha() -> String {
    "A".repeat(43)
}

struct Fixture {
    admin: PgPool,
    schema: String,
    pool: PgPool,
    master: MasterKey,
    objects: Memory,
}
impl Fixture {
    async fn new() -> Self {
        let url =
            std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
        assert!(matches!(
            reqwest::Url::parse(&url).unwrap().host_str(),
            Some("localhost" | "127.0.0.1" | "::1")
        ));
        let admin = PgPool::connect(&url).await.unwrap();
        let schema = format!("drive_{}", uuid::Uuid::new_v4().simple());
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .unwrap();
        let search = schema.clone();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |c, _| {
                let search = search.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={search}"))
                        .execute(c)
                        .await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../../migrations/0091_drive.sql"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!(
            "../../migrations/0098_drive_cleanup_and_thread_delivery.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        Self {
            admin,
            schema,
            pool,
            master: MasterKey::parse(&b64.encode([7u8; 32])).unwrap(),
            objects: Memory::default(),
        }
    }
    fn drive(&self) -> Drive<'_> {
        Drive::new(&self.pool, &self.master, &self.objects)
    }
    async fn file(
        &self,
        access: &Access,
        parent: Option<&str>,
        name: &str,
        body: &[u8],
    ) -> wire::Item {
        let drive = self.drive();
        let upload = drive
            .start_upload(
                access,
                wire::StartUpload {
                    upload_id: format!("up-{}", name.replace('.', "-")),
                    parent_id: parent.map(str::to_owned),
                    item_id: None,
                    name: name.into(),
                    size_bytes: body.len(),
                    expected_version: None,
                },
                1,
            )
            .await
            .unwrap();
        self.objects.upload(&upload, body).await;
        drive
            .commit_upload(
                access,
                wire::Commit {
                    upload_id: upload.upload_id,
                    sha256: sha(),
                },
                2,
            )
            .await
            .unwrap()
    }
    async fn drop(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn files_round_trip_sealed_through_object_storage_with_versions() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let folder = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "zappers".into(),
            },
            1,
        )
        .await
        .unwrap();
    let body: Vec<u8> = (0..parts::PART_BYTES + 10)
        .map(|i| (i % 251) as u8)
        .collect();
    let file = f.file(&alice, Some(&folder.id), "NOTES.md", &body).await;
    assert_eq!(file.version, Some(1));
    assert_eq!(file.size_bytes, Some(body.len() as u64));
    let mut tx = f.pool.begin().await.unwrap();
    drive.lock_tree_tx(&mut tx, &alice).await.unwrap();
    for (root, version, code) in [
        (&folder.id[..], 2, "drive_version_not_found"),
        ("unrelated", 1, "zapper_file_not_found"),
    ] {
        assert_eq!(
            drive
                .resolve_version(&mut tx, &alice, Some(root), &file.id, Some(version))
                .await
                .err()
                .unwrap()
                .code,
            code
        );
    }
    let pinned = drive
        .resolve_version(&mut tx, &alice, Some(&folder.id), &file.id, Some(1))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        drive.read_resolved(pinned).await.unwrap(),
        (body.clone(), 1)
    );
    // Object storage never holds the plaintext, and keys never name the scope.
    assert!(
        f.objects
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|(k, v)| k.starts_with("drive/")
                && !k.contains("alice")
                && v.as_slice() != &body[..10])
    );
    let content = drive.content(&alice, &file.id, None, 3).await.unwrap();
    assert_eq!(f.objects.download(&content), body);

    // A new version needs the version it replaces; a stale one conflicts.
    let next = drive
        .start_upload(
            &alice,
            wire::StartUpload {
                upload_id: "v2".into(),
                parent_id: Some(folder.id.clone()),
                item_id: Some(file.id.clone()),
                name: "NOTES.md".into(),
                size_bytes: 5,
                expected_version: Some(1),
            },
            4,
        )
        .await
        .unwrap();
    f.objects.upload(&next, b"hello").await;
    let updated = drive
        .commit_upload(
            &alice,
            wire::Commit {
                upload_id: "v2".into(),
                sha256: sha(),
            },
            5,
        )
        .await
        .unwrap();
    assert_eq!(updated.version, Some(2));
    // Committing again returns the same item.
    assert_eq!(
        drive
            .commit_upload(
                &alice,
                wire::Commit {
                    upload_id: "v2".into(),
                    sha256: sha()
                },
                6
            )
            .await
            .unwrap()
            .version,
        Some(2)
    );
    let first = drive.content(&alice, &file.id, Some(1), 7).await.unwrap();
    assert_eq!(f.objects.download(&first), body);
    let stale = drive
        .start_upload(
            &alice,
            wire::StartUpload {
                upload_id: "stale".into(),
                parent_id: Some(folder.id.clone()),
                item_id: Some(file.id.clone()),
                name: "NOTES.md".into(),
                size_bytes: 1,
                expected_version: Some(1),
            },
            8,
        )
        .await
        .unwrap();
    f.objects.upload(&stale, b"x").await;
    assert!(
        drive
            .commit_upload(
                &alice,
                wire::Commit {
                    upload_id: "stale".into(),
                    sha256: sha()
                },
                9
            )
            .await
            .is_err()
    );
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn commit_refuses_missing_parts_and_sweep_purges_abandoned_uploads() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let upload = drive
        .start_upload(
            &alice,
            wire::StartUpload {
                upload_id: "partial".into(),
                parent_id: None,
                item_id: None,
                name: "big.bin".into(),
                size_bytes: parts::PART_BYTES * 2,
                expected_version: None,
            },
            1,
        )
        .await
        .unwrap();
    // Repeating start returns the same object and key.
    let again = drive
        .start_upload(
            &alice,
            wire::StartUpload {
                upload_id: "partial".into(),
                parent_id: None,
                item_id: None,
                name: "big.bin".into(),
                size_bytes: parts::PART_BYTES * 2,
                expected_version: None,
            },
            2,
        )
        .await
        .unwrap();
    assert_eq!(
        (upload.object_id.clone(), upload.key.clone()),
        (again.object_id, again.key)
    );
    let key = cipher::key(&upload.key).unwrap();
    let sealed = cipher::seal(
        &key,
        &upload.object_id,
        0,
        parts::PART_BYTES * 2,
        &vec![1; parts::PART_BYTES],
    );
    let first = upload.parts[0]
        .url
        .trim_start_matches("https://objects.test/")
        .split_once('?')
        .unwrap()
        .0
        .to_owned();
    f.objects.put(&first, &sealed).await.unwrap();
    assert!(
        drive
            .commit_upload(
                &alice,
                wire::Commit {
                    upload_id: "partial".into(),
                    sha256: sha()
                },
                3
            )
            .await
            .is_err()
    );
    assert!(drive.list(&alice, None).await.unwrap().is_empty());
    assert_eq!(drive.sweep_uploads(UPLOAD_EXPIRES_MS).await.unwrap(), 0);
    assert_eq!(drive.sweep_uploads(UPLOAD_EXPIRES_MS + 2).await.unwrap(), 0);
    assert!(f.objects.0.lock().unwrap().is_empty());
    let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_drive_uploads")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(pending, 1);
    assert_eq!(
        drive
            .sweep_uploads(UPLOAD_EXPIRES_MS + 60_003)
            .await
            .unwrap(),
        1
    );
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn items_are_private_to_their_creator_until_shared_and_children_inherit() {
    let f = Fixture::new().await;
    let (alice, bob, admin) = (
        member("alice", "member"),
        member("bob", "member"),
        member("root", "admin"),
    );
    let drive = f.drive();
    let folder = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "plans".into(),
            },
            1,
        )
        .await
        .unwrap();
    let file = f
        .file(&alice, Some(&folder.id), "launch.md", b"secret")
        .await;
    // Bob can't see, read or find it, and neither can an admin: private
    // items follow the same rules as private chats.
    assert!(drive.list(&bob, None).await.unwrap().is_empty());
    assert!(drive.content(&bob, &file.id, None, 3).await.is_err());
    assert!(drive.list(&admin, None).await.unwrap().is_empty());
    // Another scope never sees it.
    assert!(
        drive
            .list(&personal("alice"), None)
            .await
            .unwrap()
            .is_empty()
    );

    let policy: SharingPolicy = serde_json::from_value(serde_json::json!({
        "audience": "private",
        "permission": "view",
        "creatorSubject": "alice",
        "creatorMembershipId": "m-alice",
        "grants": [{"membershipId": "m-bob", "permission": "view"}],
        "revision": 2,
    }))
    .unwrap();
    drive
        .share(&alice, &file.id, Some(policy.clone()), 4)
        .await
        .unwrap();
    assert!(drive.content(&bob, &file.id, None, 4).await.is_ok());
    assert_eq!(
        drive
            .child(&bob, Some(&folder.id), "launch.md")
            .await
            .unwrap_err()
            .code,
        "drive_item_not_found"
    );
    assert!(drive.child(&bob, None, "plans").await.unwrap().is_none());
    drive
        .share(&alice, &folder.id, Some(policy), 4)
        .await
        .unwrap();
    assert_eq!(
        drive
            .child(&bob, Some(&folder.id), "launch.md")
            .await
            .unwrap()
            .unwrap()
            .id,
        file.id
    );
    drive.share(&alice, &file.id, None, 4).await.unwrap();
    let listed = drive.list(&bob, Some(&folder.id)).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].access, wire::Access::View);
    assert_eq!(
        f.objects
            .download(&drive.content(&bob, &file.id, None, 5).await.unwrap()),
        b"secret"
    );
    // View doesn't allow writes.
    assert!(
        drive
            .create_folder(
                &bob,
                wire::NewFolder {
                    parent_id: Some(folder.id.clone()),
                    name: "x".into()
                },
                6
            )
            .await
            .is_err()
    );
    assert!(drive.delete(&bob, &file.id, 6).await.is_err());

    // Moving the file to the top level keeps exactly who can see it.
    drive
        .change(
            &alice,
            &file.id,
            wire::Change {
                move_to_top: true,
                ..Default::default()
            },
            7,
        )
        .await
        .unwrap();
    assert_eq!(drive.list(&bob, None).await.unwrap().len(), 2);
    // A folder can't move into itself.
    let child = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: Some(folder.id.clone()),
                name: "inner".into(),
            },
            8,
        )
        .await
        .unwrap();
    assert!(
        drive
            .change(
                &alice,
                &folder.id,
                wire::Change {
                    parent_id: Some(child.id.clone()),
                    ..Default::default()
                },
                9
            )
            .await
            .is_err()
    );
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn names_are_unique_per_folder_and_delete_removes_the_subtree() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let folder = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "reports".into(),
            },
            1,
        )
        .await
        .unwrap();
    assert!(
        drive
            .create_folder(
                &alice,
                wire::NewFolder {
                    parent_id: None,
                    name: "reports".into()
                },
                2
            )
            .await
            .is_err()
    );
    for bad in ["", ".", "..", "a/b", " padded"] {
        assert!(
            drive
                .create_folder(
                    &alice,
                    wire::NewFolder {
                        parent_id: None,
                        name: bad.into()
                    },
                    2
                )
                .await
                .is_err(),
            "{bad:?}"
        );
    }
    let file = f.file(&alice, Some(&folder.id), "day-1.md", b"ok").await;
    drive.delete(&alice, &folder.id, 3).await.unwrap();
    assert!(drive.list(&alice, None).await.unwrap().is_empty());
    assert!(drive.content(&alice, &file.id, None, 4).await.is_err());
    // The name is free again.
    drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "reports".into(),
            },
            5,
        )
        .await
        .unwrap();
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn uploads_bind_creator_target_and_deadline_and_recheck_revoked_access() {
    let f = Fixture::new().await;
    let (alice, bob) = (member("alice", "member"), member("bob", "member"));
    let drive = f.drive();
    let folder = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "shared".into(),
            },
            1,
        )
        .await
        .unwrap();
    let policy = |grants| {
        serde_json::from_value::<SharingPolicy>(serde_json::json!({"audience":"private","permission":"view","creatorSubject":"alice","creatorMembershipId":"m-alice","grants":grants,"revision":2})).unwrap()
    };
    drive
        .share(
            &alice,
            &folder.id,
            Some(policy(
                serde_json::json!([{"membershipId":"m-bob","permission":"edit"}]),
            )),
            2,
        )
        .await
        .unwrap();
    let request = wire::StartUpload {
        upload_id: "pending".into(),
        parent_id: Some(folder.id.clone()),
        item_id: None,
        name: "notes.md".into(),
        size_bytes: 1,
        expected_version: None,
    };
    let upload = drive.start_upload(&bob, request.clone(), 3).await.unwrap();
    f.objects.upload(&upload, b"x").await;
    assert!(
        drive
            .start_upload(&alice, request.clone(), 4)
            .await
            .is_err()
    );
    assert!(
        drive
            .commit_upload(
                &alice,
                wire::Commit {
                    upload_id: request.upload_id.clone(),
                    sha256: sha()
                },
                4
            )
            .await
            .is_err()
    );
    let near_expiry = drive
        .start_upload(&bob, request.clone(), UPLOAD_EXPIRES_MS - 1000)
        .await
        .unwrap();
    assert_eq!(near_expiry.object_id, upload.object_id);
    assert_eq!(near_expiry.expires_at, 3 + UPLOAD_EXPIRES_MS);
    assert!(
        drive
            .start_upload(&bob, request.clone(), 3 + UPLOAD_EXPIRES_MS)
            .await
            .is_err()
    );
    drive
        .share(&alice, &folder.id, Some(policy(serde_json::json!([]))), 5)
        .await
        .unwrap();
    assert!(drive.start_upload(&bob, request.clone(), 6).await.is_err());
    assert!(
        drive
            .commit_upload(
                &bob,
                wire::Commit {
                    upload_id: request.upload_id.clone(),
                    sha256: sha()
                },
                6
            )
            .await
            .is_err()
    );
    // An exact retry of a replacement is allowed, but a different version is not.
    let file = f.file(&alice, None, "original", b"x").await;
    let replace = wire::StartUpload {
        upload_id: "replace".into(),
        parent_id: None,
        item_id: Some(file.id),
        name: "original".into(),
        size_bytes: 1,
        expected_version: Some(1),
    };
    drive
        .start_upload(&alice, replace.clone(), 7)
        .await
        .unwrap();
    let mut changed = replace.clone();
    changed.expected_version = Some(2);
    assert!(drive.start_upload(&alice, changed, 8).await.is_err());
    let mut changed = replace;
    changed.item_id = Some("other".into());
    assert!(drive.start_upload(&alice, changed, 8).await.is_err());
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn expired_upload_cleanup_is_fenced_and_failed_prefixes_do_not_starve_others() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let mut uploads = vec![];
    for i in 0..2 {
        let upload = drive
            .start_upload(
                &alice,
                wire::StartUpload {
                    upload_id: format!("up{i}"),
                    parent_id: None,
                    item_id: None,
                    name: format!("file{i}"),
                    size_bytes: 1,
                    expected_version: None,
                },
                1,
            )
            .await
            .unwrap();
        f.objects.upload(&upload, b"x").await;
        uploads.push(upload);
    }
    f.objects
        .1
        .lock()
        .unwrap()
        .insert(drive.object_prefix(&alice.owner_id, &uploads[0].object_id));
    assert!(
        drive
            .commit_upload(
                &alice,
                wire::Commit {
                    upload_id: "up0".into(),
                    sha256: sha()
                },
                UPLOAD_EXPIRES_MS + 2
            )
            .await
            .is_err()
    );
    assert_eq!(drive.sweep_uploads(UPLOAD_EXPIRES_MS + 2).await.unwrap(), 0);
    assert_eq!(
        drive
            .sweep_uploads(UPLOAD_EXPIRES_MS + 60_003)
            .await
            .unwrap(),
        1
    );
    let remaining: Vec<String> = sqlx::query_scalar("SELECT upload_id FROM zuse_drive_uploads")
        .fetch_all(&f.pool)
        .await
        .unwrap();
    assert_eq!(remaining, ["up0"]);
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn tree_mutations_preserve_private_descendants_versions_and_depth_limits() {
    let f = Fixture::new().await;
    let (alice, bob) = (member("alice", "member"), member("bob", "member"));
    let drive = f.drive();
    let folder = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "root".into(),
            },
            1,
        )
        .await
        .unwrap();
    let child = f.file(&alice, Some(&folder.id), "private.md", b"x").await;
    let private=serde_json::from_value::<SharingPolicy>(serde_json::json!({"audience":"private","permission":"view","creatorSubject":"alice","creatorMembershipId":"m-alice","grants":[],"revision":2})).unwrap();
    drive
        .share(&alice, &child.id, Some(private.clone()), 2)
        .await
        .unwrap();
    let mut shared = serde_json::to_value(private.clone()).unwrap();
    shared["grants"] = serde_json::json!([{"membershipId":"m-bob","permission":"edit"}]);
    drive
        .share(
            &alice,
            &folder.id,
            Some(serde_json::from_value(shared).unwrap()),
            3,
        )
        .await
        .unwrap();
    assert!(drive.delete(&bob, &folder.id, 4).await.is_err());
    let mut tx = f.pool.begin().await.unwrap();
    assert!(
        drive
            .folder_snapshot_tx(&mut tx, &bob, &folder.id)
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    assert!(drive.content(&alice, &child.id, None, 4).await.is_ok());
    // Reject self-revocation before the policy commits.
    assert!(
        drive
            .share(&bob, &folder.id, Some(private), 5)
            .await
            .is_err()
    );
    assert!(drive.list(&bob, Some(&folder.id)).await.is_ok());
    let mut tx = f.pool.begin().await.unwrap();
    assert!(
        drive
            .check_version_tx(&mut tx, &alice, &child.id, Some(2))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    let mut parent = folder.id;
    for i in 1..=63 {
        parent = drive
            .create_folder(
                &alice,
                wire::NewFolder {
                    parent_id: Some(parent),
                    name: format!("level{i}"),
                },
                6,
            )
            .await
            .unwrap()
            .id;
    }
    let leaf = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "leaf".into(),
            },
            6,
        )
        .await
        .unwrap();
    drive
        .change(
            &alice,
            &leaf.id,
            wire::Change {
                parent_id: Some(parent.clone()),
                ..Default::default()
            },
            6,
        )
        .await
        .unwrap();
    assert!(
        drive
            .create_folder(
                &alice,
                wire::NewFolder {
                    parent_id: Some(leaf.id),
                    name: "too-deep".into()
                },
                6
            )
            .await
            .is_err()
    );
    let top = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "move".into(),
            },
            6,
        )
        .await
        .unwrap();
    let empty = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: Some(top.id.clone()),
                name: "empty".into(),
            },
            6,
        )
        .await
        .unwrap();
    let mut tx = f.pool.begin().await.unwrap();
    let snapshot = drive
        .folder_snapshot_tx(&mut tx, &alice, &top.id)
        .await
        .unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].path, "empty");
    assert_eq!(snapshot[0].item_id.as_ref(), Some(&empty.id));
    assert_eq!(snapshot[0].version, 0);
    tx.rollback().await.unwrap();
    assert_eq!(
        drive
            .change(
                &alice,
                &top.id,
                wire::Change {
                    parent_id: Some(parent),
                    ..Default::default()
                },
                7
            )
            .await
            .unwrap_err()
            .code,
        "drive_tree_too_deep"
    );
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn concurrent_folder_moves_cannot_make_a_cycle_and_upload_slots_are_atomic() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let a = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "a".into(),
            },
            1,
        )
        .await
        .unwrap();
    let b = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "b".into(),
            },
            1,
        )
        .await
        .unwrap();
    let (one, two) = tokio::join!(
        drive.change(
            &alice,
            &a.id,
            wire::Change {
                parent_id: Some(b.id.clone()),
                ..Default::default()
            },
            2
        ),
        drive.change(
            &alice,
            &b.id,
            wire::Change {
                parent_id: Some(a.id.clone()),
                ..Default::default()
            },
            2
        )
    );
    assert_ne!(one.is_ok(), two.is_ok());
    let starts = futures::future::join_all((0..66).map(|n| {
        drive.start_upload(
            &alice,
            wire::StartUpload {
                upload_id: format!("quota{n}"),
                parent_id: None,
                item_id: None,
                name: format!("file{n}"),
                size_bytes: 1,
                expected_version: None,
            },
            3,
        )
    }))
    .await;
    assert_eq!(starts.iter().filter(|result| result.is_ok()).count(), 64);
    for upload in starts.iter().flatten() {
        f.objects.upload(upload, b"x").await;
    }
    let expired = UPLOAD_EXPIRES_MS + 4;
    assert_eq!(drive.sweep_uploads(expired).await.unwrap(), 0);
    assert_eq!(drive.sweep_uploads(expired + 60_001).await.unwrap(), 16);
    assert_eq!(f.objects.0.lock().unwrap().len(), 16);
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn legacy_deep_items_remain_readable_and_cycles_fail_closed() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let root = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "legacy".into(),
            },
            1,
        )
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_drive_items(owner_id,item_id,parent_id,name,kind,created_by,created_at,updated_at) SELECT 'alice','legacy-'||n,CASE WHEN n=1 THEN $1 ELSE 'legacy-'||(n-1) END,'level-'||n,'folder','alice',1,1 FROM generate_series(1,64)n")
        .bind(&root.id).execute(&f.pool).await.unwrap();
    let file = f.file(&alice, None, "legacy-file", b"legacy").await;
    sqlx::query(
        "UPDATE zuse_drive_items SET parent_id='legacy-64' WHERE owner_id='alice' AND item_id=$1",
    )
    .bind(&file.id)
    .execute(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        drive.get_bytes(&alice, &file.id, None).await.unwrap().0,
        b"legacy"
    );
    assert_eq!(
        drive.list(&alice, Some("legacy-64")).await.unwrap().len(),
        1
    );
    assert!(
        drive
            .create_folder(
                &alice,
                wire::NewFolder {
                    parent_id: Some("legacy-64".into()),
                    name: "new-too-deep".into()
                },
                3
            )
            .await
            .is_err()
    );
    let renamed = drive
        .change(
            &alice,
            &root.id,
            wire::Change {
                name: Some("renamed".into()),
                ..Default::default()
            },
            3,
        )
        .await
        .unwrap();
    assert_eq!(renamed.name, "renamed");
    drive.delete(&alice, &root.id, 4).await.unwrap();
    let a = drive
        .create_folder(
            &alice,
            wire::NewFolder {
                parent_id: None,
                name: "cycle".into(),
            },
            5,
        )
        .await
        .unwrap();
    sqlx::query(
        "UPDATE zuse_drive_items SET parent_id=item_id WHERE owner_id='alice' AND item_id=$1",
    )
    .bind(&a.id)
    .execute(&f.pool)
    .await
    .unwrap();
    assert!(drive.list(&alice, Some(&a.id)).await.is_err());
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn commit_rechecks_expiry_after_waiting_for_tree_lock() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let upload = drive
        .start_upload(
            &alice,
            wire::StartUpload {
                upload_id: "short".into(),
                parent_id: None,
                item_id: None,
                name: "short".into(),
                size_bytes: 1,
                expected_version: None,
            },
            100,
        )
        .await
        .unwrap();
    f.objects.upload(&upload, b"x").await;
    sqlx::query("UPDATE zuse_drive_uploads SET expires_at=120 WHERE owner_id='alice'")
        .execute(&f.pool)
        .await
        .unwrap();
    let mut blocker = f.pool.begin().await.unwrap();
    drive.lock_tree_tx(&mut blocker, &alice).await.unwrap();
    let release = async move {
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        blocker.commit().await.unwrap();
    };
    let (commit, ()) = tokio::join!(
        drive.commit_upload(
            &alice,
            wire::Commit {
                upload_id: "short".into(),
                sha256: sha()
            },
            110
        ),
        release
    );
    assert_eq!(commit.unwrap_err().code, "drive_upload_expired");
    assert!(drive.list(&alice, None).await.unwrap().is_empty());
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn retry_and_commit_recheck_expiry_after_row_wait_and_storage_verification() {
    let mut f = Fixture::new().await;
    f.objects.2 = Some(std::time::Duration::from_millis(150));
    let alice = personal("alice");
    let drive = f.drive();
    let request = wire::StartUpload {
        upload_id: "short".into(),
        parent_id: None,
        item_id: None,
        name: "short".into(),
        size_bytes: 1,
        expected_version: None,
    };
    let upload = drive
        .start_upload(&alice, request.clone(), 100)
        .await
        .unwrap();
    f.objects.upload(&upload, b"x").await;
    let mut blocker = f.pool.begin().await.unwrap();
    sqlx::query("UPDATE zuse_drive_uploads SET expires_at=200 WHERE owner_id='alice'")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let mut retry_tx = f.pool.begin().await.unwrap();
    let release = async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        blocker.commit().await.unwrap();
    };
    let (retry, ()) = tokio::join!(
        drive.start_upload_tx(&mut retry_tx, &alice, request, 100),
        release
    );
    assert_eq!(retry.err().unwrap().code, "drive_upload_expired");
    retry_tx.rollback().await.unwrap();
    let commit = drive
        .commit_upload(
            &alice,
            wire::Commit {
                upload_id: upload.upload_id,
                sha256: sha(),
            },
            100,
        )
        .await;
    assert_eq!(commit.unwrap_err().code, "drive_upload_expired");
    assert!(drive.list(&alice, None).await.unwrap().is_empty());
    f.drop().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn connection_wait_counts_against_retry_and_commit_deadlines() {
    let f = Fixture::new().await;
    let alice = personal("alice");
    let drive = f.drive();
    let request = wire::StartUpload {
        upload_id: "pool-wait".into(),
        parent_id: None,
        item_id: None,
        name: "wait".into(),
        size_bytes: 1,
        expected_version: None,
    };
    let upload = drive
        .start_upload(&alice, request.clone(), 1)
        .await
        .unwrap();
    f.objects.upload(&upload, b"x").await;
    let mut held = vec![];
    for _ in 0..f.pool.options().get_max_connections() {
        held.push(f.pool.acquire().await.unwrap());
    }
    let release = async move {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        drop(held);
    };
    let near_expiry = UPLOAD_EXPIRES_MS - 150;
    let (retry, commit, ()) = tokio::join!(
        drive.start_upload(&alice, request, near_expiry),
        drive.commit_upload(
            &alice,
            wire::Commit {
                upload_id: upload.upload_id,
                sha256: sha()
            },
            near_expiry
        ),
        release
    );
    assert_eq!(retry.err().unwrap().code, "drive_upload_expired");
    assert_eq!(commit.unwrap_err().code, "drive_upload_expired");
    assert!(drive.list(&alice, None).await.unwrap().is_empty());
    f.drop().await;
}
