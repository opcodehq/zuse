//! Messages the engine was handed and has not had confirmed. They survive a
//! restart, in the order they were sent.
use super::*;

impl DocsStore {
    /// Save a message, or its new state in its old place.
    pub fn save_outgoing(&self, message: &str, body: &str) -> Result<(), StoreError> {
        store_blocking(|| {
            self.conn().execute(
                "INSERT INTO message_outbox(message_id,body) VALUES(?1,?2)
                 ON CONFLICT(message_id) DO UPDATE SET body=excluded.body",
                params![message, body],
            )?;
            Ok(())
        })
    }
    pub fn remove_outgoing(&self, message: &str) -> Result<(), StoreError> {
        store_blocking(|| {
            self.conn().execute(
                "DELETE FROM message_outbox WHERE message_id=?1",
                params![message],
            )?;
            Ok(())
        })
    }
    pub fn outgoing(&self) -> Result<Vec<String>, StoreError> {
        store_blocking(|| {
            let conn = self.conn();
            let mut rows = conn.prepare("SELECT body FROM message_outbox ORDER BY ordinal")?;
            let bodies = rows
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            Ok(bodies)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unconfirmed_messages_survive_a_restart_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = DocsStore::open(dir.path()).unwrap();
        for (id, body) in [("a", "1"), ("b", "2"), ("c", "3"), ("a", "1 again")] {
            store.save_outgoing(id, body).unwrap();
        }
        store.remove_outgoing("b").unwrap();
        drop(store);
        let store = DocsStore::open(dir.path()).unwrap();
        assert_eq!(store.outgoing().unwrap(), ["1 again", "3"]);
    }
}
