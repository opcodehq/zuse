//! Drive against real PostgreSQL in an isolated schema, with an in-memory
//! object store standing in for R2.
use super::*;
use crate::auth::{Membership, MembershipRole, Principal};
use base64::Engine as _;
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default)]
struct Memory(Mutex<BTreeMap<String, Vec<u8>>>);
#[async_trait::async_trait]
impl Objects for Memory {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, ApiError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), ApiError> {
        self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
        Ok(())
    }
    fn supports_purge(&self) -> bool {
        true
    }
    async fn purge_prefix(&self, prefix: &str) -> Result<bool, ApiError> {
        self.0.lock().unwrap().retain(|k, _| !k.starts_with(prefix));
        Ok(true)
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
        sqlx::raw_sql(include_str!("../../migrations/0089_drive.sql"))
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
    assert_eq!(drive.sweep_uploads(UPLOAD_EXPIRES_MS + 2).await.unwrap(), 1);
    assert!(f.objects.0.lock().unwrap().is_empty());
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
        .share(&alice, &folder.id, Some(policy), 4)
        .await
        .unwrap();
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
