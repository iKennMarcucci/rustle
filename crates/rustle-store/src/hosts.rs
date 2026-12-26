use rustle_remote::{Auth, Host, HostStore, HostStoreError, HostUid};

use crate::sqlite::{Row, SqlError, Value};
use crate::store::SqliteStore;

const HOST_COLUMNS: &str =
    "uid, name, address, user, port, auth, identity, jump_uid, save_output, created, updated";

impl From<SqlError> for HostStoreError {
    fn from(error: SqlError) -> Self {
        HostStoreError::Database(error.message)
    }
}

/// Names an authentication method in the index.
///
/// # Arguments
/// * `auth` - The method.
///
/// # Returns
/// `agent`, `key` or `password`.
fn auth_name(auth: Auth) -> &'static str {
    match auth {
        Auth::Agent => "agent",
        Auth::Key => "key",
        Auth::Password => "password",
    }
}

/// Reads an authentication method from the index.
///
/// # Arguments
/// * `name` - The stored name.
///
/// # Returns
/// The method, `None` for an unknown name.
fn auth_of(name: &str) -> Option<Auth> {
    match name {
        "agent" => Some(Auth::Agent),
        "key" => Some(Auth::Key),
        "password" => Some(Auth::Password),
        _ => None,
    }
}

/// Builds a host from one row of `HOST_COLUMNS`.
///
/// # Arguments
/// * `row` - The row.
///
/// # Returns
/// The host, `None` when its uid or method is damaged.
fn host_of(row: &Row<'_>) -> Option<Host> {
    Some(Host {
        uid: HostUid::parse(&row.text(0))?,
        name: row.text(1),
        address: row.text(2),
        user: row.text(3),
        port: row.opt_int(4).and_then(|port| u16::try_from(port).ok()),
        auth: auth_of(&row.text(5))?,
        identity: row.text(6),
        jump: row.opt_text(7).and_then(|jump| HostUid::parse(&jump)),
        save_output: row.int(8) != 0,
        created_ms: row.int(9),
        updated_ms: row.int(10),
    })
}

impl HostStore for SqliteStore {
    fn hosts(&self) -> Result<Vec<Host>, HostStoreError> {
        let rows = self.connection.query(
            &format!("SELECT {HOST_COLUMNS} FROM ssh_hosts ORDER BY id"),
            &[],
            host_of,
        )?;
        Ok(rows.into_iter().flatten().collect())
    }

    fn save_host(&mut self, host: &Host) -> Result<(), HostStoreError> {
        let uid = host.uid.to_string();
        let jump = host.jump.map(|jump| jump.to_string());
        self.connection.execute(
            "INSERT INTO ssh_hosts (uid, name, address, user, port, auth, identity, jump_uid, save_output, created, updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT(uid) DO UPDATE SET name = excluded.name, address = excluded.address, user = excluded.user, port = excluded.port, auth = excluded.auth, identity = excluded.identity, jump_uid = excluded.jump_uid, save_output = excluded.save_output, created = excluded.created, updated = excluded.updated",
            &[
                Value::Text(&uid),
                Value::Text(&host.name),
                Value::Text(&host.address),
                Value::Text(&host.user),
                Value::from(host.port.map(i64::from)),
                Value::Text(auth_name(host.auth)),
                Value::Text(&host.identity),
                jump.as_deref().map_or(Value::Null, Value::Text),
                Value::Int(i64::from(host.save_output)),
                Value::Int(host.created_ms),
                Value::Int(host.updated_ms),
            ],
        )?;
        Ok(())
    }

    fn delete_host(&mut self, uid: &HostUid) -> Result<Vec<HostUid>, HostStoreError> {
        let uid = uid.to_string();
        self.connection.transaction(|| {
            let dependents = self.connection.query(
                "SELECT uid FROM ssh_hosts WHERE jump_uid = ?1 ORDER BY id",
                &[Value::Text(&uid)],
                |row| HostUid::parse(&row.text(0)),
            )?;
            self.connection.execute(
                "UPDATE ssh_hosts SET jump_uid = NULL WHERE jump_uid = ?1",
                &[Value::Text(&uid)],
            )?;
            let removed = self
                .connection
                .execute("DELETE FROM ssh_hosts WHERE uid = ?1", &[Value::Text(&uid)])?;
            if removed == 0 {
                return Err(HostStoreError::UnknownHost);
            }
            Ok(dependents.into_iter().flatten().collect())
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::sqlite::Connection;
    use crate::store::INDEX_FILE;
    use std::fs;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("rustle-hosts-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn host(byte: u8) -> Host {
        let mut host = Host::new(
            HostUid::from_bytes([byte; 16]),
            &format!("Host {byte}"),
            &format!("h{byte}.example.com"),
            10,
        );
        host.updated_ms = 20;
        host
    }

    #[test]
    fn every_field_round_trips() {
        let scratch = Scratch::new("fields");
        let mut store = SqliteStore::open(&scratch.0).unwrap();
        assert_eq!(store.hosts().unwrap(), Vec::new());
        let jump = host(1);
        let mut full = host(2);
        full.user = "deploy".to_string();
        full.port = Some(2222);
        full.auth = Auth::Key;
        full.identity = "~/.ssh/id_ed25519".to_string();
        full.jump = Some(jump.uid);
        full.save_output = true;
        let mut password = host(3);
        password.auth = Auth::Password;
        password.port = Some(u16::MAX);
        for host in [&jump, &full, &password] {
            store.save_host(host).unwrap();
        }
        assert_eq!(
            store.hosts().unwrap(),
            vec![jump.clone(), full.clone(), password.clone()]
        );
        full.name = "Renamed".to_string();
        full.port = None;
        full.jump = None;
        full.save_output = false;
        full.updated_ms = 99;
        store.save_host(&full).unwrap();
        drop(store);
        let store = SqliteStore::open(&scratch.0).unwrap();
        assert_eq!(store.hosts().unwrap(), vec![jump, full, password]);
    }

    #[test]
    fn deleting_a_jump_host_clears_its_dependents() {
        let scratch = Scratch::new("delete");
        let mut store = SqliteStore::open(&scratch.0).unwrap();
        let jump = host(1);
        let mut a = host(2);
        a.jump = Some(jump.uid);
        let mut b = host(3);
        b.jump = Some(jump.uid);
        let c = host(4);
        for host in [&jump, &a, &b, &c] {
            store.save_host(host).unwrap();
        }
        assert_eq!(store.delete_host(&jump.uid).unwrap(), vec![a.uid, b.uid]);
        let left = store.hosts().unwrap();
        assert_eq!(left.len(), 3);
        assert!(left.iter().all(|host| host.jump.is_none()));
        assert_eq!(
            store.delete_host(&jump.uid),
            Err(HostStoreError::UnknownHost)
        );
        assert_eq!(store.delete_host(&c.uid).unwrap(), Vec::new());
        assert_eq!(store.hosts().unwrap().len(), 2);
    }

    #[test]
    fn damaged_rows_are_skipped() {
        let scratch = Scratch::new("damaged");
        let mut store = SqliteStore::open(&scratch.0).unwrap();
        store.save_host(&host(1)).unwrap();
        drop(store);
        Connection::open(&scratch.0.join(INDEX_FILE))
            .unwrap()
            .batch("INSERT INTO ssh_hosts (uid, name, address, user, port, auth, identity, jump_uid, save_output, created, updated) VALUES ('nothex', 'x', 'x', '', NULL, 'agent', '', 'zz', 0, 1, 1); INSERT INTO ssh_hosts (uid, name, address, user, port, auth, identity, jump_uid, save_output, created, updated) VALUES ('22222222222222222222222222222222', 'y', 'y', '', 70000, 'key', '', 'zz', 1, 1, 1);")
            .unwrap();
        let store = SqliteStore::open(&scratch.0).unwrap();
        let hosts = store.hosts().unwrap();
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[1].port, None);
        assert_eq!(hosts[1].jump, None);
        assert!(hosts[1].save_output);
    }

    #[test]
    fn a_version_three_index_gains_hosts_and_the_new_columns() {
        let scratch = Scratch::new("v3");
        drop(SqliteStore::open(&scratch.0).unwrap());
        let index = scratch.0.join(INDEX_FILE);
        Connection::open(&index)
            .unwrap()
            .batch("DROP TABLE ssh_hosts; ALTER TABLE sessions DROP COLUMN host_uid; ALTER TABLE job_variables DROP COLUMN stored; PRAGMA user_version = 3;")
            .unwrap();
        let mut store = SqliteStore::open(&scratch.0).unwrap();
        assert_eq!(
            store
                .connection
                .query_int("PRAGMA user_version", &[])
                .unwrap(),
            Some(4)
        );
        let columns = |table: &str| {
            store
                .connection
                .query(
                    &format!("SELECT name FROM pragma_table_info('{table}')"),
                    &[],
                    |row| Some(row.text(0)),
                )
                .unwrap()
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        };
        assert!(columns("sessions").contains(&"host_uid".to_string()));
        assert!(columns("job_variables").contains(&"stored".to_string()));
        store.save_host(&host(5)).unwrap();
        assert_eq!(store.hosts().unwrap(), vec![host(5)]);
        drop(store);
        Connection::open(&index)
            .unwrap()
            .batch("PRAGMA user_version = 5;")
            .unwrap();
        assert!(SqliteStore::open(&scratch.0).is_err());
    }
}
