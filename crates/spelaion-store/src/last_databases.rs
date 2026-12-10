//! The database a connection's new query tabs open on (SDB-636): the last one the user chose in
//! a tab's database picker, for a connection that opens other databases of its server (ADR-074,
//! ADR-094). Local data only: a row is the store key of a connection (its folder's scope, empty
//! for a personal one, and its id) and a database name. Choosing the connection's own database
//! removes the row, so a connection without one opens on its own, as before.

use rusqlite::{OptionalExtension, params};

use crate::{Store, StoreError};

pub(crate) const MIGRATION: &str = "
create table last_databases (
    workspace   text not null,
    connection  text not null check (length(connection) > 0),
    database    text not null check (length(database) > 0),
    primary key (workspace, connection)
);
";

impl Store {
    /// Keeps `database` as the one the connection's new query tabs open on; `None` (its own
    /// database was chosen) forgets it.
    pub fn set_last_database(
        &self,
        workspace: &str,
        connection: &str,
        database: Option<&str>,
    ) -> Result<(), StoreError> {
        if connection.is_empty() {
            return Err(StoreError::new(
                "a connection's database needs its id".into(),
            ));
        }
        match database {
            Some("") => Err(StoreError::new("a database needs a name".into())),
            Some(database) => {
                self.conn.execute(
                    "insert into last_databases (workspace, connection, database)
                     values (?1, ?2, ?3)
                     on conflict (workspace, connection) do update set database = excluded.database",
                    params![workspace, connection, database],
                )?;
                Ok(())
            }
            None => {
                self.forget_last_database(workspace, connection)?;
                Ok(())
            }
        }
    }

    /// The database the connection's new query tabs open on, if the user chose one.
    pub fn last_database(
        &self,
        workspace: &str,
        connection: &str,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "select database from last_databases where workspace = ?1 and connection = ?2",
                params![workspace, connection],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Whether the connection had one (it was deleted, or no longer opens it).
    pub fn forget_last_database(
        &self,
        workspace: &str,
        connection: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.execute(
            "delete from last_databases where workspace = ?1 and connection = ?2",
            params![workspace, connection],
        )? > 0)
    }
}

#[cfg(test)]
mod tests {
    use crate::Store;
    use crate::tests::temp;

    #[test]
    fn the_last_database_is_kept_per_connection_and_folder() {
        let path = temp("last-databases");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.last_database("/repo", "shop").unwrap(), None);
        store
            .set_last_database("/repo", "shop", Some("billing"))
            .unwrap();
        store
            .set_last_database("/repo", "shop", Some("archive"))
            .unwrap();
        store.set_last_database("", "shop", Some("other")).unwrap();
        assert_eq!(
            store.last_database("/repo", "shop").unwrap().as_deref(),
            Some("archive")
        );
        assert_eq!(
            store.last_database("", "shop").unwrap().as_deref(),
            Some("other")
        );
        assert_eq!(store.last_database("/other", "shop").unwrap(), None);
        assert!(store.set_last_database("/repo", "", Some("x")).is_err());
        assert!(store.set_last_database("/repo", "shop", Some("")).is_err());
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.last_database("/repo", "shop").unwrap().as_deref(),
            Some("archive")
        );
        // Its own database chosen: nothing is kept, and the other folder's stays.
        store.set_last_database("/repo", "shop", None).unwrap();
        assert_eq!(store.last_database("/repo", "shop").unwrap(), None);
        assert!(store.forget_last_database("", "shop").unwrap());
        assert!(!store.forget_last_database("", "shop").unwrap());
    }

    #[test]
    fn a_moved_connection_takes_its_last_database_along() {
        let store = Store::open(&temp("last-databases-moved")).unwrap();
        store
            .set_last_database("/repo", "old", Some("billing"))
            .unwrap();
        store
            .set_last_database("/repo", "new", Some("stale"))
            .unwrap();
        store
            .move_connection_settings(Some("/repo"), "old", "new")
            .unwrap();
        assert_eq!(store.last_database("/repo", "old").unwrap(), None);
        assert_eq!(
            store.last_database("/repo", "new").unwrap().as_deref(),
            Some("billing")
        );
    }
}
