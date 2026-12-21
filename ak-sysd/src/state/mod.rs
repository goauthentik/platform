use std::sync::{Arc, Mutex};

use eyre::Result;
use rusqlite::Connection;

pub mod sessions;

pub use sessions::{SessionRecord, SessionStore};

/// Persistent state for ak-sysd, replacing Go's bbolt-backed `*state.State`.
#[derive(Debug)]
pub struct StateStore {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone)]
pub struct TroubleshootNode {
    pub bucket: String,
    pub kv: Vec<(String, String)>,
    pub children: Vec<Self>,
}

/// `CREATE TABLE IF NOT EXISTS` leaves tables of older state files as they were.
fn add_column_if_missing(conn: &Connection, table: &str, column: &str, ty: &str) -> Result<()> {
    let exists = conn
        .prepare(&format!(
            "SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"
        ))?
        .exists([column])?;
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ty}"))?;
    }
    Ok(())
}

impl StateStore {
    pub fn open(path: &str) -> Result<Self> {
        if let Some(parent) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        tracing::info!(path, "Opening state file");
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS sessions (
                id           TEXT PRIMARY KEY,
                username     TEXT NOT NULL,
                token_hash   TEXT NOT NULL,
                expires_at   INTEGER,
                created_at   INTEGER NOT NULL,
                pid          INTEGER,
                ppid         INTEGER,
                local_socket TEXT,
                opened       INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS domain_cache (
                domain            TEXT PRIMARY KEY,
                agent_config_json TEXT,
                brand_json        TEXT,
                last_updated      INTEGER
            );
            CREATE TABLE IF NOT EXISTS component_state (
                component TEXT NOT NULL,
                key       TEXT NOT NULL,
                value     TEXT NOT NULL,
                PRIMARY KEY (component, key)
            );
            ",
        )?;
        add_column_if_missing(&conn, "sessions", "ssh_public_key", "TEXT")?;
        add_column_if_missing(&conn, "sessions", "wts_session_id", "INTEGER")?;
        add_column_if_missing(&conn, "sessions", "pid_started_at", "INTEGER")?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn sessions(&self) -> SessionStore {
        SessionStore::new(Arc::clone(&self.conn))
    }

    #[tracing::instrument(skip_all, fields(domain))]
    pub async fn domain_cache_get(&self, domain: &str) -> Result<Option<(String, String, i64)>> {
        let conn = Arc::clone(&self.conn);
        let domain = domain.to_owned();
        tokio::task::spawn_blocking(move || -> Result<_> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut stmt = conn.prepare(
                "SELECT agent_config_json, brand_json, last_updated FROM domain_cache WHERE \
                 domain = ?1",
            )?;
            let mut rows = stmt.query(rusqlite::params![domain])?;
            if let Some(row) = rows.next()? {
                let cfg: Option<String> = row.get(0)?;
                let brand: Option<String> = row.get(1)?;
                let updated: Option<i64> = row.get(2)?;
                Ok(Some((
                    cfg.unwrap_or_default(),
                    brand.unwrap_or_default(),
                    updated.unwrap_or(0),
                )))
            } else {
                Ok(None)
            }
        })
        .await?
    }

    #[tracing::instrument(skip_all, fields(domain))]
    pub async fn domain_cache_set(
        &self,
        domain: &str,
        agent_config_json: &str,
        brand_json: &str,
        last_updated: i64,
    ) -> Result<()> {
        let conn = Arc::clone(&self.conn);
        let domain = domain.to_owned();
        let agent_config_json = agent_config_json.to_owned();
        let brand_json = brand_json.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute(
                "INSERT INTO domain_cache (domain, agent_config_json, brand_json, last_updated)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(domain) DO UPDATE SET
                    agent_config_json = excluded.agent_config_json,
                    brand_json = excluded.brand_json,
                    last_updated = excluded.last_updated",
                rusqlite::params![domain, agent_config_json, brand_json, last_updated],
            )?;
            Ok(())
        })
        .await?
    }

    pub fn component_kv(&self, component: &str) -> ComponentKv {
        ComponentKv {
            conn: Arc::clone(&self.conn),
            component: component.to_owned(),
        }
    }

    /// Adapts bbolt's nested-bucket tree to SQLite's flat-table model:
    /// root -> one child per table -> one child per row (bucket label
    /// "<table>#<primary-key-value>", kv = that row's columns).
    pub async fn inspect(&self) -> Result<TroubleshootNode> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> Result<TroubleshootNode> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut tables_stmt = conn.prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )?;
            let table_names: Vec<String> = tables_stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .filter_map(|r| r.ok())
                .collect();

            let mut root = TroubleshootNode {
                bucket: "root".to_owned(),
                kv: vec![],
                children: vec![],
            };

            for table in table_names {
                let mut table_node = TroubleshootNode {
                    bucket: table.clone(),
                    kv: vec![],
                    children: vec![],
                };

                let query = format!("SELECT * FROM {table}");
                let mut stmt = conn.prepare(&query)?;
                let col_names: Vec<String> = stmt.column_names().map(|s| s.to_owned()).collect();
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let mut kv = vec![];
                    for (i, name) in col_names.iter().enumerate() {
                        let value: String = match row.get_ref(i)? {
                            rusqlite::types::ValueRef::Null => "NULL".to_owned(),
                            rusqlite::types::ValueRef::Integer(v) => v.to_string(),
                            rusqlite::types::ValueRef::Real(v) => v.to_string(),
                            rusqlite::types::ValueRef::Text(v) => {
                                String::from_utf8_lossy(v).to_string()
                            }
                            rusqlite::types::ValueRef::Blob(_) => "<blob>".to_owned(),
                        };
                        kv.push((name.clone(), value));
                    }
                    let pk = kv.first().map_or_default(|(_, v)| v.clone());
                    table_node.children.push(TroubleshootNode {
                        bucket: format!("{table}#{pk}"),
                        kv,
                        children: vec![],
                    });
                }
                root.children.push(table_node);
            }

            Ok(root)
        })
        .await?
    }
}

pub struct ComponentKv {
    conn: Arc<Mutex<Connection>>,
    component: String,
}

impl ComponentKv {
    #[tracing::instrument(skip_all, fields(key))]
    pub async fn get(&self, key: &str) -> Result<Option<String>> {
        let conn = Arc::clone(&self.conn);
        let component = self.component.clone();
        let key = key.to_owned();
        tokio::task::spawn_blocking(move || -> Result<Option<String>> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut stmt = conn
                .prepare("SELECT value FROM component_state WHERE component = ?1 AND key = ?2")?;
            let mut rows = stmt.query(rusqlite::params![component, key])?;
            if let Some(row) = rows.next()? {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
        .await?
    }

    #[tracing::instrument(skip_all, fields(key))]
    pub async fn set(&self, key: &str, value: &str) -> Result<()> {
        let conn = Arc::clone(&self.conn);
        let component = self.component.clone();
        let key = key.to_owned();
        let value = value.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute(
                "INSERT INTO component_state (component, key, value) VALUES (?1, ?2, ?3)
                 ON CONFLICT(component, key) DO UPDATE SET value = excluded.value",
                rusqlite::params![component, key, value],
            )?;
            Ok(())
        })
        .await?
    }
}

#[cfg(any(test, debug_assertions))]
#[expect(clippy::unwrap_used, reason = "test helpers")]
pub mod testutils {
    use tempfile::TempDir;

    use crate::state::StateStore;

    pub fn test_store() -> StateStore {
        let dir = TempDir::new().unwrap();
        let path = dir.keep().join("ak-sysd-state.db");
        StateStore::open(path.to_str().unwrap()).unwrap()
    }
}

#[cfg(test)]
mod test {
    use crate::state::testutils;

    #[tokio::test]
    async fn test_state() {
        let store = testutils::test_store();
        let kv = store.component_kv("comp");
        kv.set("foo", "bar").await.expect("set");
        assert_eq!(
            kv.get("foo")
                .await
                .expect("get not fail")
                .expect("get not empty"),
            "bar"
        );
    }

    /// A state file from before `ssh_public_key` existed must open and keep its sessions.
    #[tokio::test]
    async fn test_old_sessions_table_gains_ssh_public_key() -> eyre::Result<()> {
        let path = tempfile::TempDir::new()?.keep().join("old-state.db");
        let path = path.to_str().ok_or_else(|| eyre::eyre!("non-utf8 path"))?;
        rusqlite::Connection::open(path)?.execute_batch(
            "CREATE TABLE sessions (
                id TEXT PRIMARY KEY, username TEXT NOT NULL, token_hash TEXT NOT NULL,
                expires_at INTEGER, created_at INTEGER NOT NULL, pid INTEGER, ppid INTEGER,
                local_socket TEXT, opened INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO sessions (id, username, token_hash, created_at) VALUES ('old', 'u', 'h', \
             1);",
        )?;

        // Twice: the second open must not try to add the column again.
        drop(crate::state::StateStore::open(path)?);
        let sessions = crate::state::StateStore::open(path)?.sessions();
        let mut old = sessions
            .get("old")
            .await?
            .ok_or_else(|| eyre::eyre!("old session lost"))?;
        assert_eq!(old.ssh_public_key, None);
        assert_eq!((old.wts_session_id, old.pid_started_at), (None, None));

        old.ssh_public_key = Some("ssh-ed25519 AAAA".into());
        sessions.update(&old).await?;
        old.wts_session_id = Some(2);
        old.pid_started_at = Some(7);
        sessions.update(&old).await?;
        let reread = sessions
            .get("old")
            .await?
            .map(|s| (s.ssh_public_key, s.wts_session_id, s.pid_started_at));
        assert_eq!(
            reread,
            Some((Some("ssh-ed25519 AAAA".into()), Some(2), Some(7)))
        );
        Ok(())
    }
}
