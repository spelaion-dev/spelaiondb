//! The connections the user used recently (SDB-603), for the welcome screen (ADR-100, point 3).
//! Local data only: a row is the store key of a connection (its folder's scope, empty for a
//! personal one, and its id) and when the app last opened a session on it. Never its name, its
//! host, its connection string or anything secret: the app shows what the connection's file says
//! now, and only for a connection that is still there.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{Store, StoreError, now_ms};

/// Most recent connections kept; the oldest beyond it are dropped. More than the welcome screen
/// shows, so connections of a folder that is closed for now do not push the others out.
pub const MAX_RECENT_CONNECTIONS: usize = 20;

pub(crate) const MIGRATION: &str = "
create table recent_connections (
    workspace   text not null,
    connection  text not null check (length(connection) > 0),
    used_ms     integer not null,
    primary key (workspace, connection)
);
";

/// A connection used recently, as kept: whose it is and when it was last used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentConnection {
    /// The store scope of its folder (ADR-075); empty for a personal connection.
    pub workspace: String,
    pub connection: String,
    pub used_ms: i64,
}

impl Store {
    /// Puts a connection first in the recent connections, keeping the newest
    /// [`MAX_RECENT_CONNECTIONS`].
    pub fn use_recent_connection(
        &mut self,
        workspace: &str,
        connection: &str,
    ) -> Result<(), StoreError> {
        if connection.is_empty() {
            return Err(StoreError::new("a recent connection needs an id".into()));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Strictly newer than the newest one, so two connections used in the same millisecond
        // keep their order.
        let newest: Option<i64> = tx
            .query_row("select max(used_ms) from recent_connections", [], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        let at = now_ms().max(newest.map_or(i64::MIN, |n| n.saturating_add(1)));
        tx.execute(
            "insert into recent_connections (workspace, connection, used_ms) values (?1, ?2, ?3)
             on conflict (workspace, connection) do update set used_ms = excluded.used_ms",
            params![workspace, connection, at],
        )?;
        tx.execute(
            "delete from recent_connections where (workspace, connection) not in
                 (select workspace, connection from recent_connections
                  order by used_ms desc limit ?1)",
            [MAX_RECENT_CONNECTIONS as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The recent connections, newest first.
    pub fn recent_connections(&self) -> Result<Vec<RecentConnection>, StoreError> {
        let mut statement = self.conn.prepare(
            "select workspace, connection, used_ms from recent_connections
             order by used_ms desc, workspace, connection limit ?1",
        )?;
        let rows = statement.query_map([MAX_RECENT_CONNECTIONS as i64], |r| {
            Ok(RecentConnection {
                workspace: r.get(0)?,
                connection: r.get(1)?,
                used_ms: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether the connection was among the recent ones (a deleted connection leaves them).
    pub fn forget_recent_connection(
        &self,
        workspace: &str,
        connection: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.execute(
            "delete from recent_connections where workspace = ?1 and connection = ?2",
            params![workspace, connection],
        )? > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MIGRATIONS;
    use crate::tests::temp;

    fn listed(store: &Store) -> Vec<(String, String)> {
        store
            .recent_connections()
            .unwrap()
            .into_iter()
            .map(|r| (r.workspace, r.connection))
            .collect()
    }

    fn key(workspace: &str, connection: &str) -> (String, String) {
        (workspace.to_string(), connection.to_string())
    }

    #[test]
    fn recent_connections_are_newest_first_without_duplicates_and_bounded() {
        let path = temp("recent-connections");
        let mut store = Store::open(&path).unwrap();
        for i in 0..(MAX_RECENT_CONNECTIONS + 5) {
            store
                .use_recent_connection("/repo", &format!("db{i}"))
                .unwrap();
        }
        store.use_recent_connection("/repo", "db7").unwrap();
        let recent = store.recent_connections().unwrap();
        assert_eq!(recent.len(), MAX_RECENT_CONNECTIONS);
        assert_eq!(recent[0].connection, "db7");
        assert_eq!(
            recent[1].connection,
            format!("db{}", MAX_RECENT_CONNECTIONS + 4)
        );
        assert!(recent.windows(2).all(|w| w[0].used_ms > w[1].used_ms));
        assert_eq!(recent.iter().filter(|r| r.connection == "db7").count(), 1);
        // The oldest ones went (db7 came back to the front).
        assert!(!recent.iter().any(|r| r.connection == "db0"));
        assert!(store.use_recent_connection("/repo", "").is_err());
        drop(store);
        assert_eq!(
            Store::open(&path)
                .unwrap()
                .recent_connections()
                .unwrap()
                .len(),
            MAX_RECENT_CONNECTIONS
        );
    }

    #[test]
    fn the_same_id_in_another_folder_or_personal_is_another_connection() {
        let mut store = Store::open(&temp("recent-connections-folders")).unwrap();
        store.use_recent_connection("/a", "prod/orders").unwrap();
        store.use_recent_connection("/b", "prod/orders").unwrap();
        store.use_recent_connection("", "prod/orders").unwrap();
        assert_eq!(
            listed(&store),
            [
                key("", "prod/orders"),
                key("/b", "prod/orders"),
                key("/a", "prod/orders")
            ]
        );
        // Forgetting one leaves the others.
        assert!(store.forget_recent_connection("/b", "prod/orders").unwrap());
        assert!(!store.forget_recent_connection("/b", "prod/orders").unwrap());
        assert_eq!(
            listed(&store),
            [key("", "prod/orders"), key("/a", "prod/orders")]
        );
    }

    #[test]
    fn a_moved_connection_keeps_its_place_and_never_takes_another_s() {
        let mut store = Store::open(&temp("recent-connections-move")).unwrap();
        // A stale row under the new id, older than the moved connection's.
        store.use_recent_connection("/repo", "team/shop").unwrap();
        store.use_recent_connection("/repo", "shop").unwrap();
        store.use_recent_connection("/other", "shop").unwrap();
        let used = store.recent_connections().unwrap()[1].used_ms;
        store
            .move_connection_settings(Some("/repo"), "shop", "team/shop")
            .unwrap();
        let recent = store.recent_connections().unwrap();
        assert_eq!(
            recent
                .iter()
                .map(|r| (r.workspace.as_str(), r.connection.as_str(), r.used_ms))
                .collect::<Vec<_>>(),
            [
                ("/other", "shop", recent[0].used_ms),
                ("/repo", "team/shop", used)
            ]
        );
        // A personal connection moves under the personal scope.
        store.use_recent_connection("", "~/old").unwrap();
        store
            .move_connection_settings(None, "~/old", "~/dev/old")
            .unwrap();
        assert_eq!(listed(&store)[0], key("", "~/dev/old"));
    }

    #[test]
    fn the_migration_keeps_what_the_store_already_had() {
        let path = temp("recent-connections-migration");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            let before = MIGRATIONS
                .iter()
                .position(|migration| *migration == MIGRATION)
                .unwrap();
            for migration in &MIGRATIONS[..before] {
                conn.execute_batch(migration).unwrap();
            }
            conn.pragma_update(None, "user_version", before as i64)
                .unwrap();
            conn.execute_batch("insert into recent_files values('/q/a.sql', 5);")
                .unwrap();
        }
        let mut store = Store::open(&path).unwrap();
        assert_eq!(store.recent_files().unwrap()[0].path, "/q/a.sql");
        // Nothing was used before.
        assert!(store.recent_connections().unwrap().is_empty());
        store.use_recent_connection("", "~/local").unwrap();
        assert_eq!(listed(&store), [key("", "~/local")]);
        // The checks are the table's own: nothing without an id gets in behind the functions.
        assert!(
            store
                .conn
                .execute(
                    "insert into recent_connections (workspace, connection, used_ms)
                     values ('', '', 0)",
                    [],
                )
                .is_err()
        );
    }
}
