use super::{Field, Secret};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use std::{num::NonZeroU32, path::PathBuf};
use zeroize::Zeroizing;

pub(super) struct Vault {
    pub path: PathBuf,
    pub item: [u8; 32],
}

fn key(passphrase: &str, salt: &[u8]) -> Option<aead::LessSafeKey> {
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

impl Vault {
    fn open(&self, create: bool) -> Option<Connection> {
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if create {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let db = Connection::open_with_flags(&self.path, flags).ok()?;
        if create {
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS items(id BLOB PRIMARY KEY, sealed BLOB NOT NULL);
                CREATE TABLE IF NOT EXISTS orders(id BLOB PRIMARY KEY);",
            )
            .ok()?;
        }
        Some(db)
    }

    pub fn saved(&self) -> bool {
        self.open(false)
            .and_then(|db| {
                db.query_row(
                    "SELECT 1 FROM items WHERE id=?1",
                    [self.item.as_slice()],
                    |_| Ok(()),
                )
                .ok()
            })
            .is_some()
    }

    pub fn forget(&self) -> bool {
        self.open(false).is_some_and(|db| {
            db.execute("DELETE FROM items WHERE id=?1", [self.item.as_slice()])
                .ok()
                == Some(1)
        })
    }

    pub fn save(
        &self,
        passphrase: &str,
        fields: &[Field],
        values: &[Secret],
        live: impl Fn() -> bool,
    ) -> Option<()> {
        if !(12..=1024).contains(&passphrase.len()) || !fields.iter().any(|field| field.reusable) {
            return None;
        }
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        SystemRandom::new().fill(&mut salt).ok()?;
        SystemRandom::new().fill(&mut nonce).ok()?;
        let key = key(passphrase, &salt)?;
        let mut data = Zeroizing::new(Vec::new());
        for (field, value) in fields.iter().zip(values) {
            if field.reusable {
                data.extend_from_slice(&(value.len() as u32).to_be_bytes());
                data.extend_from_slice(value.as_bytes());
            }
        }
        key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(self.item),
            &mut *data,
        )
        .ok()?;
        let sealed = [salt.as_slice(), nonce.as_slice(), data.as_slice()].concat();
        if !live() {
            return None;
        }
        self.open(true)?
            .execute(
                "INSERT INTO items VALUES (?1, ?2)",
                params![self.item.as_slice(), sealed],
            )
            .ok()?;
        Some(())
    }

    pub fn unlock(&self, passphrase: &str, fields: &[Field]) -> Option<Vec<Option<Secret>>> {
        let sealed: Vec<u8> = self
            .open(false)?
            .query_row(
                "SELECT sealed FROM items WHERE id=?1 AND length(sealed) BETWEEN 44 AND 33000",
                [self.item.as_slice()],
                |r| r.get(0),
            )
            .ok()?;
        let key = key(passphrase, sealed.get(..16)?)?;
        let nonce = aead::Nonce::try_assume_unique_for_key(sealed.get(16..28)?).ok()?;
        let mut bytes = Zeroizing::new(sealed.get(28..)?.to_vec());
        let mut plain: &[u8] = key
            .open_in_place(nonce, aead::Aad::from(self.item), bytes.as_mut_slice())
            .ok()?;
        let mut values = Vec::new();
        for field in fields {
            values.push(if field.reusable {
                let len = u32::from_be_bytes(plain.get(..4)?.try_into().ok()?) as usize;
                let end = 4usize.checked_add(len)?;
                let value = std::str::from_utf8(plain.get(4..end)?).ok()?;
                plain = plain.get(end..)?;
                Some(Secret::new(value.to_owned()))
            } else {
                None
            });
        }
        plain.is_empty().then_some(values)
    }

    pub fn reserve(&self, origin: &str, order: &str) -> bool {
        let id = Sha256::digest(format!("{origin}/{order}"));
        self.open(true).is_some_and(|db| {
            db.execute("INSERT INTO orders VALUES (?1)", [id.as_slice()])
                .ok()
                == Some(1)
        })
    }
}
