//! Ties a Windows sign-in through the credential provider to the Terminal Services
//! session it logs on to, so the session can be ended when the sign-in expires.
//!
//! Windows reuses session IDs and pids, so the session is checked at every step:
//! - at sign-in, its ID is read from the caller's pipe token (the kernel's word), and only kept
//!   when the caller is SYSTEM, which `LogonUI` is, and it isn't session 0;
//! - on a logon or unlock, a record is only opened when it was created in that session moments ago
//!   and the session's user, asked from Windows, is the record's user. The session's `winlogon.exe`
//!   (SYSTEM, lives exactly as long as the session) is recorded with its start time;
//! - on a logoff, every record of that session is dropped, so a later session reusing the ID can't
//!   inherit one;
//! - on expiry, the session is only logged off when Windows still reports the record's user in it,
//!   and the recorded `winlogon.exe` is still running, started at the same time, in the same
//!   session. Anything else fails closed: no logoff.
//!
//! Everything here but [`sys`] is plain logic, so it's tested on every platform.

use eyre::Result;

use crate::state::{SessionRecord, SessionStore};

#[cfg(windows)]
pub(super) mod sys;

/// How long a sign-in may wait for its session to report the logon or unlock.
pub(super) const LOGON_WINDOW_SECS: i64 = 5 * 60;
/// Allowance for a clock that moved backwards between sign-in and logon.
const CLOCK_SKEW_SECS: i64 = 60;

/// The service control manager reported a change of a Terminal Services session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WtsSessionChanged {
    pub(crate) session_id: u32,
    pub(crate) change: WtsChange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WtsChange {
    Logon,
    Unlock,
    Logoff,
}

/// Who Windows says is logged on to a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WtsUser {
    pub name: String,
    pub domain: String,
}

/// A process as Windows reports it now: which session it runs in and when it started
/// (a FILETIME, 100ns since 1601), which tells it apart from a later one reusing the pid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProcessStamp {
    pub pid: u32,
    pub session_id: u32,
    pub started_at: i64,
}

/// What sysd asks Windows about sessions; faked in tests.
pub(super) trait WtsQuery {
    /// Who is logged on to `session_id`, if anyone.
    fn session_user(&self, session_id: u32) -> Option<WtsUser>;
    /// The session's `winlogon.exe`, if it has exactly one running as SYSTEM.
    fn session_anchor(&self, session_id: u32) -> Option<ProcessStamp>;
    /// `pid` as it is now, if it is still running.
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "only the Windows expiry path asks")
    )]
    fn process(&self, pid: u32) -> Option<ProcessStamp>;
}

/// The session to bind a sign-in to: the caller's, but only for SYSTEM (the credential
/// provider runs inside `LogonUI`) and never session 0, where no one logs on.
pub(crate) fn bindable_session(caller_is_system: bool, session_id: Option<u32>) -> Option<u32> {
    session_id.filter(|id| caller_is_system && *id != 0)
}

/// Whether `user` is the account `record_username` names. The credential provider
/// logs on to the local account named like the authentik user, compared without case
/// (`usernames_match` in `credprovider`); a qualified `DOMAIN\user` must match both.
pub(crate) fn user_matches(record_username: &str, user: &WtsUser) -> bool {
    if user.name.is_empty() {
        return false;
    }
    match record_username.rsplit_once('\\') {
        Some((domain, name)) => {
            domain.eq_ignore_ascii_case(&user.domain) && name.eq_ignore_ascii_case(&user.name)
        }
        None => record_username.eq_ignore_ascii_case(&user.name),
    }
}

/// The sign-in that `session_id` just logged on or unlocked with: the newest record
/// not opened yet, created in that session within [`LOGON_WINDOW_SECS`], for `user`.
pub(super) fn pick_for_logon<'a>(
    records: &'a [SessionRecord],
    session_id: u32,
    user: &WtsUser,
    now: i64,
) -> Option<&'a SessionRecord> {
    records
        .iter()
        .filter(|r| !r.opened && r.wts_session_id == Some(session_id))
        .filter(|r| {
            r.created_at >= now - LOGON_WINDOW_SECS && r.created_at <= now + CLOCK_SKEW_SECS
        })
        .filter(|r| user_matches(&r.username, user))
        .max_by_key(|r| r.created_at)
}

/// Whether an expired `record` may log off its session, given who Windows reports in
/// it now and how its recorded process looks now. Fails closed: a missing user, a
/// different user, a process that is gone, restarted (other start time) or in another
/// session, or a record without a process, all mean no.
pub(super) fn may_log_off(
    record: &SessionRecord,
    current_user: Option<&WtsUser>,
    current_process: Option<ProcessStamp>,
) -> bool {
    let (Some(session_id), Some(pid), Some(started_at)) =
        (record.wts_session_id, record.pid, record.pid_started_at)
    else {
        return false;
    };
    record.opened
        && session_id != 0
        && current_user.is_some_and(|user| user_matches(&record.username, user))
        && current_process
            == Some(ProcessStamp {
                pid,
                session_id,
                started_at,
            })
}

/// Applies a session change to the stored records. Returns the record a logon or unlock
/// opened, if any.
pub(super) async fn handle_change(
    store: &SessionStore,
    event: WtsSessionChanged,
    query: &(impl WtsQuery + Sync),
    now: i64,
) -> Result<Option<String>> {
    let WtsSessionChanged { session_id, change } = event;
    if session_id == 0 {
        return Ok(None);
    }
    let records = store.all().await?;
    let in_session = records
        .iter()
        .filter(|r| r.wts_session_id == Some(session_id));
    match change {
        WtsChange::Logoff => {
            for record in in_session {
                store.delete(&record.id).await?;
            }
        }
        WtsChange::Logon | WtsChange::Unlock => {
            let Some(user) = query.session_user(session_id) else {
                tracing::debug!(session_id, "no user in session, nothing to open");
                return Ok(None);
            };
            let Some(record) = pick_for_logon(&records, session_id, &user, now) else {
                // A password logon, or a sign-in for another user or session.
                tracing::debug!(session_id, ?change, "no authentik sign-in for session");
                return Ok(None);
            };
            let mut opened = record.clone();
            opened.opened = true;
            let anchor = query
                .session_anchor(session_id)
                .filter(|p| p.session_id == session_id);
            if anchor.is_none() {
                // Still opened (it is this user's logon), but it can't be told apart from
                // a later session reusing the ID, so expiry won't log it off.
                tracing::warn!(session_id, "no winlogon.exe for session");
            }
            opened.pid = anchor.map(|a| a.pid);
            opened.pid_started_at = anchor.map(|a| a.started_at);
            store.update(&opened).await?;
            tracing::info!(session_id, ?change, user = user.name, "opened session");
            // The new sign-in replaces earlier ones of the session (an unlock renews it).
            for older in in_session.filter(|r| r.id != opened.id) {
                store.delete(&older.id).await?;
            }
            return Ok(Some(opened.id));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const STARTED: i64 = 134_000_000_000_000_000;

    fn user(name: &str) -> WtsUser {
        WtsUser {
            name: name.to_owned(),
            domain: "DESKTOP-1".to_owned(),
        }
    }

    fn stamp(pid: u32, session_id: u32, started_at: i64) -> ProcessStamp {
        ProcessStamp {
            pid,
            session_id,
            started_at,
        }
    }

    fn record(id: &str, username: &str, session: Option<u32>, created_at: i64) -> SessionRecord {
        SessionRecord {
            id: id.to_owned(),
            username: username.to_owned(),
            token_hash: "h".to_owned(),
            created_at,
            wts_session_id: session,
            ..Default::default()
        }
    }

    fn opened(id: &str, username: &str, session: u32, pid: u32) -> SessionRecord {
        SessionRecord {
            opened: true,
            pid: Some(pid),
            pid_started_at: Some(STARTED),
            ..record(id, username, Some(session), NOW)
        }
    }

    struct Fake {
        user: Option<WtsUser>,
        anchor: Option<ProcessStamp>,
    }

    impl WtsQuery for Fake {
        fn session_user(&self, _: u32) -> Option<WtsUser> {
            self.user.clone()
        }

        fn session_anchor(&self, _: u32) -> Option<ProcessStamp> {
            self.anchor
        }

        fn process(&self, _: u32) -> Option<ProcessStamp> {
            self.anchor
        }
    }

    fn fake(name: Option<&str>, anchor: Option<ProcessStamp>) -> Fake {
        Fake {
            user: name.map(user),
            anchor,
        }
    }

    fn store() -> SessionStore {
        let path = tempfile::TempDir::new()
            .expect("tempdir")
            .keep()
            .join("state.db");
        crate::state::StateStore::open(path.to_str().expect("utf8 path"))
            .expect("open state")
            .sessions()
    }

    #[test]
    fn binds_only_system_callers_outside_session_zero() {
        assert_eq!(bindable_session(true, Some(2)), Some(2));
        assert_eq!(bindable_session(false, Some(2)), None);
        assert_eq!(bindable_session(true, Some(0)), None);
        assert_eq!(bindable_session(true, None), None);
    }

    #[test]
    fn user_matching() {
        assert!(user_matches("jens", &user("Jens")));
        assert!(user_matches("desktop-1\\jens", &user("jens")));
        assert!(!user_matches("other\\jens", &user("jens")));
        assert!(!user_matches("jens", &user("jen")));
        assert!(!user_matches("", &user("")));
    }

    #[test]
    fn picks_newest_recent_sign_in_of_that_user_and_session() {
        let records = vec![
            record("old", "jens", Some(2), NOW - 30),
            record("new", "jens", Some(2), NOW - 5),
            record("other-session", "jens", Some(3), NOW - 1),
            record("other-user", "alice", Some(2), NOW - 1),
            record("unbound", "jens", None, NOW - 1),
            record("stale", "jens", Some(2), NOW - LOGON_WINDOW_SECS - 1),
            record("future", "jens", Some(2), NOW + CLOCK_SKEW_SECS + 1),
            opened("opened", "jens", 2, 500),
        ];
        let picked = pick_for_logon(&records, 2, &user("jens"), NOW).map(|r| r.id.as_str());
        assert_eq!(picked, Some("new"));
        assert!(pick_for_logon(&records, 4, &user("jens"), NOW).is_none());
        assert!(pick_for_logon(&records, 2, &user("bob"), NOW).is_none());
    }

    #[test]
    fn logs_off_only_the_same_users_same_session() {
        let rec = opened("a", "jens", 2, 500);
        let same = Some(stamp(500, 2, STARTED));
        assert!(may_log_off(&rec, Some(&user("JENS")), same));
        // The ID was reused by someone else, or the session is gone.
        assert!(!may_log_off(&rec, Some(&user("alice")), same));
        assert!(!may_log_off(&rec, None, same));
        // winlogon.exe is gone, its pid was reused, or it's another session's.
        assert!(!may_log_off(&rec, Some(&user("jens")), None));
        let restarted = Some(stamp(500, 2, STARTED + 1));
        assert!(!may_log_off(&rec, Some(&user("jens")), restarted));
        let elsewhere = Some(stamp(500, 3, STARTED));
        assert!(!may_log_off(&rec, Some(&user("jens")), elsewhere));
        // Records that never got a process, or were never opened.
        let no_pid = SessionRecord {
            pid: None,
            pid_started_at: None,
            ..rec.clone()
        };
        assert!(!may_log_off(&no_pid, Some(&user("jens")), same));
        let unopened = SessionRecord {
            opened: false,
            ..rec.clone()
        };
        assert!(!may_log_off(&unopened, Some(&user("jens")), same));
        let unbound = SessionRecord {
            wts_session_id: None,
            ..rec
        };
        assert!(!may_log_off(&unbound, Some(&user("jens")), same));
    }

    #[tokio::test]
    async fn logon_opens_sign_in_with_its_winlogon_and_replaces_earlier_ones() -> Result<()> {
        let store = store();
        store.insert(&opened("earlier", "jens", 2, 400)).await?;
        store
            .insert(&record("unlock", "jens", Some(2), NOW - 10))
            .await?;
        store
            .insert(&record("elsewhere", "jens", Some(3), NOW - 10))
            .await?;

        let ev = WtsSessionChanged {
            session_id: 2,
            change: WtsChange::Unlock,
        };
        let query = fake(Some("jens"), Some(stamp(500, 2, STARTED)));
        let opened_id = handle_change(&store, ev, &query, NOW).await?;
        assert_eq!(opened_id.as_deref(), Some("unlock"));

        let unlock = store.get("unlock").await?.expect("unlock kept");
        assert!(unlock.opened);
        assert_eq!(
            (unlock.pid, unlock.pid_started_at),
            (Some(500), Some(STARTED))
        );
        assert!(store.get("earlier").await?.is_none());
        let elsewhere = store.get("elsewhere").await?.expect("other session kept");
        assert!(!elsewhere.opened);
        Ok(())
    }

    #[tokio::test]
    async fn logon_without_a_matching_winlogon_opens_without_a_process() -> Result<()> {
        let store = store();
        store
            .insert(&record("a", "jens", Some(2), NOW - 10))
            .await?;
        let ev = WtsSessionChanged {
            session_id: 2,
            change: WtsChange::Logon,
        };
        // An anchor from another session is never taken.
        let query = fake(Some("jens"), Some(stamp(500, 3, STARTED)));
        handle_change(&store, ev, &query, NOW).await?;
        let a = store.get("a").await?.expect("kept");
        assert!(a.opened);
        assert_eq!((a.pid, a.pid_started_at), (None, None));
        Ok(())
    }

    #[tokio::test]
    async fn logon_of_another_user_opens_nothing() -> Result<()> {
        let store = store();
        store
            .insert(&record("a", "jens", Some(2), NOW - 10))
            .await?;
        let ev = WtsSessionChanged {
            session_id: 2,
            change: WtsChange::Logon,
        };
        let anchor = Some(stamp(500, 2, STARTED));
        handle_change(&store, ev, &fake(Some("alice"), anchor), NOW).await?;
        handle_change(&store, ev, &fake(None, anchor), NOW).await?;
        assert!(!store.get("a").await?.expect("kept").opened);
        Ok(())
    }

    #[tokio::test]
    async fn logoff_drops_the_sessions_records() -> Result<()> {
        let store = store();
        store.insert(&opened("a", "jens", 2, 500)).await?;
        store.insert(&record("b", "jens", Some(3), NOW)).await?;
        let ev = WtsSessionChanged {
            session_id: 2,
            change: WtsChange::Logoff,
        };
        handle_change(&store, ev, &fake(None, None), NOW).await?;
        assert!(store.get("a").await?.is_none());
        assert!(store.get("b").await?.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn session_zero_is_ignored() -> Result<()> {
        let store = store();
        store.insert(&record("a", "jens", Some(0), NOW)).await?;
        let ev = WtsSessionChanged {
            session_id: 0,
            change: WtsChange::Logon,
        };
        let query = fake(Some("jens"), Some(stamp(500, 0, STARTED)));
        handle_change(&store, ev, &query, NOW).await?;
        assert!(!store.get("a").await?.expect("kept").opened);
        Ok(())
    }
}
