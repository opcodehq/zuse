use super::{Field, Secret};
use crate::account::Account;
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const MAX_SEALED_BYTES: usize = 300_000;
const SEAL_OVERHEAD: usize = 16 + 12 + 16;

pub(crate) struct Desktop {
    path: Option<PathBuf>,
    device: String,
    account: Account,
    interns: crate::interns::Interns,
}

static DESKTOPS: LazyLock<Mutex<HashMap<String, Weak<Desktop>>>> = LazyLock::new(Default::default);

impl Desktop {
    pub(crate) fn register(
        path: &Path,
        device: &str,
        account: Account,
        interns: crate::interns::Interns,
    ) -> Arc<Self> {
        #[cfg(unix)]
        let root = path.canonicalize().ok();
        #[cfg(not(unix))]
        let root = Some(path);
        let desktop = Arc::new(Self {
            path: root.map(|root| root.join("website-vault").join("items.sqlite")),
            device: device.into(),
            account,
            interns,
        });
        let mut desktops = DESKTOPS.lock().unwrap_or_else(|e| e.into_inner());
        desktops.retain(|_, d| d.strong_count() != 0);
        desktops.insert(
            crate::profile::desktop_profile_id(path),
            Arc::downgrade(&desktop),
        );
        desktop
    }
}

#[derive(Clone)]
pub struct Vault {
    desktop: Weak<Desktop>,
    intern: String,
    session: CancellationToken,
    identity: CancellationToken,
    scope: [u8; 32],
}

pub(super) struct Reservation {
    db: Connection,
    pending: Option<[u8; 32]>,
}

impl Reservation {
    fn acquire(db: Connection, id: [u8; 32]) -> Option<Self> {
        db.execute("INSERT INTO orders VALUES (?1)", [id.as_slice()])
            .ok()?;
        Some(Self {
            db,
            pending: Some(id),
        })
    }

    pub(super) fn authorize(
        order: &mut Option<Self>,
        current: impl FnOnce() -> bool,
    ) -> Result<(), &'static str> {
        if !current() {
            return Err("cancelled");
        }
        if let Some(order) = order {
            order.pending = None;
        }
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(id) = self.pending
            && self
                .db
                .execute("DELETE FROM orders WHERE id=?1", [id.as_slice()])
                .is_err()
        {
            tracing::warn!("Could not release an unsent website order");
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Item {
    pub origin: String,
    pub kind: String,
    version: String,
}

pub fn local_vault(
    profile: &str,
    device: &str,
    owner: Option<&str>,
    intern: &str,
) -> Option<Vault> {
    let desktop = DESKTOPS.lock().ok()?.get(profile)?.upgrade()?;
    let (actor, session, identity) = desktop.account.website_session()?;
    if actor.as_deref() != owner || desktop.device != device {
        return None;
    }
    let vault = Vault {
        desktop: Arc::downgrade(&desktop),
        intern: intern.to_owned(),
        session,
        identity,
        scope: Sha256::digest(serde_json::to_vec(&(profile, device, owner, intern)).ok()?).into(),
    };
    vault.current().then_some(vault)
}

fn key(passphrase: &str, salt: &[u8]) -> Option<aead::LessSafeKey> {
    if !super::valid_passphrase(passphrase) {
        return None;
    }
    let mut bytes = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000)?,
        salt,
        passphrase.as_bytes(),
        &mut *bytes,
    );
    Some(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, bytes.as_ref()).ok()?,
    ))
}

#[cfg(unix)]
fn protect(path: &Path, create: bool) -> std::io::Result<()> {
    use std::fs::{DirBuilder, OpenOptions, Permissions};
    use std::io::ErrorKind;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    let root = path.parent().ok_or(ErrorKind::InvalidInput)?;
    if create
        && let Err(error) = DirBuilder::new().mode(0o700).create(root)
        && error.kind() != ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    let uid = unsafe { libc::geteuid() };
    let metadata = dir.metadata()?;
    if metadata.uid() != uid {
        return Err(ErrorKind::PermissionDenied.into());
    }
    if metadata.mode() & 0o7777 != 0o700 {
        dir.set_permissions(Permissions::from_mode(0o700))?;
    }
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let file = Path::new(&name);
        match file.symlink_metadata() {
            Ok(meta) if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 => {
                return Err(ErrorKind::PermissionDenied.into());
            }
            Ok(meta) if meta.mode() & 0o7777 == 0o600 => continue,
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if !suffix.is_empty() || !create {
                    continue;
                }
            }
            Err(error) => return Err(error),
        }
        let handle = OpenOptions::new()
            .read(true)
            .write(true)
            .create(create && suffix.is_empty())
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(file)?;
        let meta = handle.metadata()?;
        if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        handle.set_permissions(Permissions::from_mode(0o600))?;
    }
    Ok(())
}

impl Vault {
    pub fn same_scope(&self, other: &Self) -> bool {
        self.scope == other.scope
            && self.desktop.ptr_eq(&other.desktop)
            && self.identity_current()
            && other.current()
    }

    pub(super) fn identity_current(&self) -> bool {
        self.desktop.upgrade().is_some() && !self.identity.is_cancelled()
    }

    pub fn current(&self) -> bool {
        self.identity_current() && !self.session.is_cancelled()
    }

    fn open(&self, create: bool) -> Option<Connection> {
        let desktop = self.desktop.upgrade()?;
        let path = desktop.path.as_ref()?;
        if !self.current() {
            return None;
        }
        #[cfg(unix)]
        protect(path, create).ok()?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        #[cfg(not(unix))]
        let flags = if create {
            std::fs::create_dir_all(path.parent()?).ok()?;
            flags | OpenFlags::SQLITE_OPEN_CREATE
        } else {
            flags
        };
        let db = Connection::open_with_flags(path, flags).ok()?;
        if create {
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS saved(scope BLOB, origin TEXT, kind TEXT, version TEXT NOT NULL, sealed BLOB NOT NULL, PRIMARY KEY(scope,origin,kind));
                CREATE TABLE IF NOT EXISTS orders(id BLOB PRIMARY KEY);"
            ).ok()?;
        }
        Some(db)
    }

    pub fn manage(&self, chat: &str, forget: Option<&Item>) -> (Option<Vec<Item>>, bool) {
        let home = self.desktop.upgrade().is_some_and(|desktop| {
            desktop.interns.get(&self.intern).is_ok_and(|intern| {
                intern.config.home_device_id == desktop.device && intern.coordinator_chat_id == chat
            })
        });
        if !home || !self.current() {
            return (None, forget.is_some());
        }
        let failed = forget.is_some_and(|item| !self.forget(item));
        (self.items(), failed)
    }

    fn items(&self) -> Option<Vec<Item>> {
        if self.current() && !self.desktop.upgrade()?.path.as_ref()?.try_exists().ok()? {
            return Some(Vec::new());
        }
        let db = self.open(false)?;
        let mut query = db
            .prepare("SELECT origin,kind,version FROM saved WHERE scope=?1 ORDER BY origin,kind")
            .ok()?;
        let items = query
            .query_map([self.scope.as_slice()], |row| {
                Ok(Item {
                    origin: row.get(0)?,
                    kind: row.get(1)?,
                    version: row.get(2)?,
                })
            })
            .ok()?
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        self.current().then_some(items)
    }

    pub(super) fn saved(&self, origin: &str, kind: &str) -> Option<Item> {
        let db = self.open(false)?;
        let version = db
            .query_row(
                "SELECT version FROM saved WHERE scope=?1 AND origin=?2 AND kind=?3",
                params![self.scope.as_slice(), origin, kind],
                |row| row.get(0),
            )
            .ok()?;
        Some(Item {
            origin: origin.into(),
            kind: kind.into(),
            version,
        })
    }

    pub(super) fn forget(&self, item: &Item) -> bool {
        self.open(false).is_some_and(|db| {
            self.current()
                && db
                    .execute(
                        "DELETE FROM saved WHERE scope=?1 AND origin=?2 AND kind=?3 AND version=?4",
                        params![self.scope.as_slice(), item.origin, item.kind, item.version],
                    )
                    .ok()
                    == Some(1)
        })
    }

    fn aad(&self, item: &Item) -> Option<aead::Aad<Vec<u8>>> {
        Some(aead::Aad::from(
            serde_json::to_vec(&(self.scope, &item.origin, &item.kind, &item.version)).ok()?,
        ))
    }

    pub(super) fn encode(
        fields: &[Field],
        values: &[Secret],
    ) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        let reusable: BTreeMap<_, _> = fields
            .iter()
            .zip(values)
            .filter_map(|(field, value)| {
                field
                    .storage_key()
                    .filter(|_| !value.is_empty())
                    .map(|key| (key, value.as_str()))
            })
            .collect();
        if reusable.is_empty() {
            return Err("Fill a reusable field or choose Use once instead.");
        }
        let data = Zeroizing::new(
            serde_json::to_vec(&reusable).map_err(|_| "Couldn’t prepare this item.")?,
        );
        if data.len() + SEAL_OVERHEAD > MAX_SEALED_BYTES {
            return Err("This item is too large to save. Choose Use once instead.");
        }
        Ok(data)
    }

    pub(super) fn save(
        &self,
        origin: &str,
        kind: &str,
        passphrase: &str,
        mut data: Zeroizing<Vec<u8>>,
        live: impl Fn() -> bool,
    ) -> Option<()> {
        let item = Item {
            origin: origin.into(),
            kind: kind.into(),
            version: uuid::Uuid::new_v4().to_string(),
        };
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        SystemRandom::new().fill(&mut salt).ok()?;
        SystemRandom::new().fill(&mut nonce).ok()?;
        let key = key(passphrase, &salt)?;
        key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            self.aad(&item)?,
            &mut *data,
        )
        .ok()?;
        let sealed = [salt.as_slice(), nonce.as_slice(), data.as_slice()].concat();
        let db = self.open(true)?;
        if !live() || !self.current() {
            return None;
        }
        db.execute(
            "INSERT INTO saved VALUES (?1, ?2, ?3, ?4, ?5)",
            params![self.scope.as_slice(), origin, kind, item.version, sealed],
        )
        .ok()?;
        Some(())
    }

    pub(super) fn unlock(
        &self,
        item: &Item,
        passphrase: &str,
        fields: &[Field],
    ) -> Option<Vec<Option<Secret>>> {
        let sealed: Vec<u8> = self.open(false)?.query_row(
            "SELECT sealed FROM saved WHERE scope=?1 AND origin=?2 AND kind=?3 AND version=?4 AND length(sealed) BETWEEN ?5 AND ?6",
            params![self.scope.as_slice(), item.origin, item.kind, item.version, SEAL_OVERHEAD, MAX_SEALED_BYTES], |r| r.get(0),
        ).ok()?;
        let key = key(passphrase, sealed.get(..16)?)?;
        let nonce = aead::Nonce::try_assume_unique_for_key(sealed.get(16..28)?).ok()?;
        let mut bytes = Zeroizing::new(sealed.get(28..)?.to_vec());
        let plain = key
            .open_in_place(nonce, self.aad(item)?, bytes.as_mut_slice())
            .ok()?;
        let values: BTreeMap<String, String> = serde_json::from_slice(plain).ok()?;
        let mut values: BTreeMap<_, _> = values
            .into_iter()
            .map(|(name, value)| (name, Secret::new(value)))
            .collect();
        let found: Vec<_> = fields
            .iter()
            .map(|field| field.storage_key().and_then(|key| values.remove(&key)))
            .collect();
        (self.current() && found.iter().any(Option::is_some)).then_some(found)
    }

    pub(super) fn reserve(&self, origin: &str, order: &str) -> Option<Reservation> {
        let id = Sha256::digest(format!("{origin}/{order}"));
        Reservation::acquire(self.open(true)?, id.into())
    }
}

#[cfg(test)]
#[tokio::test]
async fn checkout_cancellation_orderings() {
    use crate::interns::{
        Interns,
        tests::{command, create},
    };
    use std::cell::RefCell;
    use tokio::sync::oneshot;
    use zuse_protocol::interns::{InternAction, InternStatus};
    thread_local! {
        static READER: RefCell<Option<(Connection, CancellationToken)>> = const { RefCell::new(None) };
    }
    let folder = tempfile::tempdir().unwrap();
    let open = || Connection::open(folder.path().join("orders.sqlite")).unwrap();
    let db = open();
    db.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))
        .unwrap();
    db.execute_batch("CREATE TABLE orders(id BLOB PRIMARY KEY);")
        .unwrap();
    for stop in ["before", "committing", "committed", "dropped", "dispatched"] {
        let cancel = CancellationToken::new();
        let writer = open();
        if stop == "before" {
            cancel.cancel();
        }
        if stop == "committing" {
            let reader = open();
            reader.execute_batch("BEGIN").unwrap();
            reader
                .query_row("SELECT COUNT(*) FROM orders", [], |_| Ok(()))
                .unwrap();
            READER.set(Some((reader, cancel.clone())));
            writer
                .busy_handler(Some(|_| {
                    let (reader, cancel) = READER.take().unwrap();
                    cancel.cancel();
                    reader.execute_batch("COMMIT").unwrap();
                    true
                }))
                .unwrap();
        }
        let mut reservation = Some(Reservation::acquire(writer, [1; 32]).unwrap());
        assert!(Reservation::acquire(open(), [1; 32]).is_none());
        if stop == "committed" {
            cancel.cancel();
        }
        if stop != "dropped" {
            let sent = Reservation::authorize(&mut reservation, || !cancel.is_cancelled());
            assert_eq!(sent.is_ok(), stop == "dispatched");
            cancel.cancel();
        }
        drop(reservation);
        assert_eq!(
            Reservation::acquire(open(), [1; 32]).is_none(),
            stop == "dispatched"
        );
    }

    let store = Interns::open(folder.path(), "local").unwrap();
    create(&store, "shop");
    let shop = store.get("shop").unwrap();
    let pause_and_resume = |phase: &str| {
        for status in [InternStatus::Paused, InternStatus::Active] {
            store
                .command(command(
                    &shop.id,
                    &format!("{phase}-{status:?}"),
                    InternAction::SetStatus { status },
                ))
                .unwrap();
        }
    };
    let new_site = || {
        Arc::new(super::Site {
            store: store.clone(),
            cancel: CancellationToken::new(),
            profile: folder.path().display().to_string(),
            device: "local".into(),
            requested: vec![],
            owner: None,
            intern_id: shop.id.clone(),
            name: shop.config.name.clone(),
            chat: shop.coordinator_chat_id.clone(),
            url: "https://shop.test/checkout".parse().unwrap(),
            purpose: "Order".into(),
            kind: "checkout".into(),
        })
    };
    let site = new_site();
    let mut pending = super::watch_requests();
    let registration = site.register().unwrap();
    let (held, ready) = oneshot::channel();
    let (release, resume) = oneshot::channel();
    let writer = open();
    let cancel = site.cancel.clone();
    {
        let _cancel = site.cancel.drop_guard_ref();
        tokio::select! {
            _ = registration.send(move || {
                let mut order = Some(Reservation::acquire(writer, [2; 32]).unwrap());
                held.send(()).unwrap();
                resume.blocking_recv().unwrap();
                Reservation::authorize(&mut order, || !cancel.is_cancelled())?;
                panic!("A cancelled order was authorized")
            }) => panic!("The held reservation finished early"),
            result = ready => result.unwrap(),
        }
    }
    assert!(site.register().is_none());
    release.send(()).unwrap();
    drop(
        pending
            .wait_for(|p| !p.loading.iter().any(|s| Arc::ptr_eq(s, &site)))
            .await
            .unwrap(),
    );
    for replay in [false, true] {
        let site = new_site();
        let _registration = site.register().unwrap();
        let mut reservation = Some(Reservation::acquire(open(), [2; 32]).unwrap());
        pause_and_resume("before");
        assert_eq!(site.cancel.is_cancelled(), !replay);
        let sent = site
            .admission(|| store.get(&shop.id).unwrap().status == InternStatus::Active)
            .is_some_and(|_guard| {
                Reservation::authorize(&mut reservation, || !site.cancel.is_cancelled()).is_ok()
            });
        assert_eq!(sent, replay);
        if sent {
            pause_and_resume("after");
        }
        drop(reservation);
        assert_eq!(Reservation::acquire(open(), [2; 32]).is_none(), sent);
    }
}
