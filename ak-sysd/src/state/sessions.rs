use std::sync::{Arc, Mutex};

use eyre::Result;
use rusqlite::{Connection, OptionalExtension as _, params};

/// Mirrors the generated `StateSession` proto message shape.
///
/// Field names match exactly: id, username, `token_hash`, `expires_at`, `created_at`,
/// pid, ppid, `local_socket`, opened, `ssh_public_key`; plus the Windows-only
/// `wts_session_id` and `pid_started_at`.
#[derive(Debug, Clone, Default)]
pub struct SessionRecord {
    pub id: String,
    pub username: String,
    pub token_hash: String,
    /// Unix seconds; `None` means never expires.
    pub expires_at: Option<i64>,
    pub created_at: i64,
    pub pid: Option<u32>,
    pub ppid: Option<u32>,
    pub local_socket: Option<String>,
    pub opened: bool,
    /// OpenSSH public key of the certificate an SSH session logged in with. Approvals
    /// asked through that session's agent tunnel must be signed by it.
    pub ssh_public_key: Option<String>,
    /// Windows: the Terminal Services session the login happened in, taken from the
    /// credential provider's pipe token at sign-in. The record is only opened once that
    /// same session reports a logon of the same user.
    pub wts_session_id: Option<u32>,
    /// Windows: when the process in `pid` started (a FILETIME), so a later process
    /// reusing the pid isn't mistaken for it.
    pub pid_started_at: Option<i64>,
}

fn row_to_record(row: &rusqlite::Row) -> rusqlite::Result<SessionRecord> {
    Ok(SessionRecord {
        id: row.get(0)?,
        username: row.get(1)?,
        token_hash: row.get(2)?,
        expires_at: row.get(3)?,
        created_at: row.get(4)?,
        pid: row.get(5)?,
        ppid: row.get(6)?,
        local_socket: row.get(7)?,
        opened: row.get::<_, i64>(8)? != 0,
        ssh_public_key: row.get(9)?,
        wts_session_id: row.get(10)?,
        pid_started_at: row.get(11)?,
    })
}

const SELECT_COLS: &str = "id, username, token_hash, expires_at, created_at, pid, ppid, \
                           local_socket, opened, ssh_public_key, wts_session_id, pid_started_at";

pub struct SessionStore {
    conn: Arc<Mutex<Connection>>,
}

impl SessionStore {
    pub(super) fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Self { conn }
    }

    pub async fn insert(&self, s: &SessionRecord) -> Result<()> {
        let conn = Arc::clone(&self.conn);
        let s = s.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute(
                "INSERT INTO sessions (id, username, token_hash, expires_at, created_at, pid, \
                 ppid, local_socket, opened, ssh_public_key, wts_session_id, pid_started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    s.id,
                    s.username,
                    s.token_hash,
                    s.expires_at,
                    s.created_at,
                    s.pid.map(i64::from),
                    s.ppid.map(i64::from),
                    s.local_socket,
                    i64::from(s.opened),
                    s.ssh_public_key,
                    s.wts_session_id.map(i64::from),
                    s.pid_started_at,
                ],
            )?;
            Ok(())
        })
        .await?
    }

    pub async fn get(&self, id: &str) -> Result<Option<SessionRecord>> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || -> Result<Option<SessionRecord>> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let query = format!("SELECT {SELECT_COLS} FROM sessions WHERE id = ?1");
            Ok(conn
                .query_row(&query, params![id], row_to_record)
                .optional()?)
        })
        .await?
    }

    pub async fn update(&self, s: &SessionRecord) -> Result<()> {
        let conn = Arc::clone(&self.conn);
        let s = s.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute(
                "INSERT INTO sessions (id, username, token_hash, expires_at, created_at, pid, \
                 ppid, local_socket, opened, ssh_public_key, wts_session_id, pid_started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET
                    username = excluded.username,
                    token_hash = excluded.token_hash,
                    expires_at = excluded.expires_at,
                    pid = excluded.pid,
                    ppid = excluded.ppid,
                    local_socket = excluded.local_socket,
                    opened = excluded.opened,
                    ssh_public_key = excluded.ssh_public_key,
                    wts_session_id = excluded.wts_session_id,
                    pid_started_at = excluded.pid_started_at",
                params![
                    s.id,
                    s.username,
                    s.token_hash,
                    s.expires_at,
                    s.created_at,
                    s.pid.map(i64::from),
                    s.ppid.map(i64::from),
                    s.local_socket,
                    i64::from(s.opened),
                    s.ssh_public_key,
                    s.wts_session_id.map(i64::from),
                    s.pid_started_at,
                ],
            )?;
            Ok(())
        })
        .await?
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        let conn = Arc::clone(&self.conn);
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
            Ok(())
        })
        .await?
    }

    /// Every record, opened or not.
    pub async fn all(&self) -> Result<Vec<SessionRecord>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> Result<Vec<SessionRecord>> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let query = format!("SELECT {SELECT_COLS} FROM sessions");
            let mut stmt = conn.prepare(&query)?;
            let rows = stmt.query_map([], row_to_record)?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
        .await?
    }

    pub async fn all_opened(&self) -> Result<Vec<SessionRecord>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || -> Result<Vec<SessionRecord>> {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let query = format!("SELECT {SELECT_COLS} FROM sessions WHERE opened != 0");
            let mut stmt = conn.prepare(&query)?;
            let rows = stmt.query_map([], row_to_record)?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
        .await?
    }
}
