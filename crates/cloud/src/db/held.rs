//! What was last read for each account, held in memory so the next read only
//! asks the database for what differs (EGRESS-1). A cap on the bytes held
//! drops the accounts read longest ago; a dropped account is read in full once.
use std::{collections::HashMap, sync::Mutex};

pub(crate) struct Held<T> {
    limit: usize,
    accounts: Mutex<Accounts<T>>,
}

struct Accounts<T> {
    by_owner: HashMap<String, Account<T>>,
    bytes: usize,
    reads: u64,
}

struct Account<T> {
    value: T,
    bytes: usize,
    read: u64,
}

impl<T: Clone> Held<T> {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            accounts: Mutex::new(Accounts {
                by_owner: HashMap::new(),
                bytes: 0,
                reads: 0,
            }),
        }
    }

    pub(crate) fn get(&self, owner: &str) -> Option<T> {
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        accounts.reads += 1;
        let read = accounts.reads;
        let account = accounts.by_owner.get_mut(owner)?;
        account.read = read;
        Some(account.value.clone())
    }

    /// Hold `value`, about `bytes` large, as what `owner` last read.
    pub(crate) fn put(&self, owner: &str, value: T, bytes: usize) {
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prior) = accounts.by_owner.remove(owner) {
            accounts.bytes -= prior.bytes;
        }
        if bytes > self.limit {
            return;
        }
        while accounts.bytes + bytes > self.limit {
            let Some(oldest) = accounts
                .by_owner
                .iter()
                .min_by_key(|(_, account)| account.read)
                .map(|(owner, _)| owner.clone())
            else {
                break;
            };
            if let Some(dropped) = accounts.by_owner.remove(&oldest) {
                accounts.bytes -= dropped.bytes;
            }
        }
        accounts.reads += 1;
        let read = accounts.reads;
        accounts.bytes += bytes;
        accounts
            .by_owner
            .insert(owner.to_owned(), Account { value, bytes, read });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_read_longest_ago_makes_room() {
        let held = Held::new(10);
        held.put("a", 1, 4);
        held.put("b", 2, 4);
        assert_eq!(held.get("a"), Some(1));
        held.put("c", 3, 4);
        assert_eq!(
            (held.get("a"), held.get("b"), held.get("c")),
            (Some(1), None, Some(3))
        );
        // Reading an account again replaces it instead of counting it twice.
        for _ in 0..5 {
            held.put("a", 4, 4);
        }
        assert_eq!((held.get("a"), held.get("c")), (Some(4), Some(3)));
        // One too large to hold is not held and pushes nobody out.
        held.put("d", 5, 11);
        assert_eq!((held.get("d"), held.get("a")), (None, Some(4)));
    }
}
