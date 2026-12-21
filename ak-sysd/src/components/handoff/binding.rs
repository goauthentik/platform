//! Whether a caller may claim a sign-in.
//!
//! It must run as the user of the OS session the sign-in opened, inside that session.
//!
//! - Linux: the sign-in's record holds the pid of the PAM process (`ak-pam` opened the session from
//!   it), which `pam_systemd` put into the logind session. That session must be a local graphical
//!   one (`Type` x11/wayland, `Remote` no, `Class` user), and the caller must run as its user,
//!   either inside it, under that user's systemd manager (`agent_starter` and desktop autostart run
//!   the agent as a `user@<uid>.service` unit), or started by ak-sysd.
//! - Windows: the record holds the Terminal Services session the credential provider signed in
//!   from, and was opened when that session logged on with the record's user. The caller must run
//!   in that session, not as SYSTEM, as that same account.
//!
//! Everything fails closed. Only [`linux`] and the [`Caller`] conversion touch the OS, so
//! the decisions are tested everywhere.

use ak_platform::net::server::creds::ProcCredentials;

use crate::state::SessionRecord;

/// What the kernel says about a caller of the handoff service.
#[derive(Clone, Debug, Default)]
pub(crate) struct Caller {
    #[cfg_attr(windows, expect(dead_code, reason = "only Linux binds by process"))]
    pub(crate) pid: Option<u32>,
    #[cfg_attr(
        all(windows, not(test)),
        expect(dead_code, reason = "only Linux binds by process and uid")
    )]
    pub(crate) uid: Option<u32>,
    #[cfg_attr(
        all(target_os = "linux", not(test)),
        expect(dead_code, reason = "only Windows binds by WTS session and account")
    )]
    pub(crate) privileged: bool,
    #[cfg_attr(
        all(target_os = "linux", not(test)),
        expect(dead_code, reason = "only Windows binds by WTS session and account")
    )]
    pub(crate) wts_session_id: Option<u32>,
    #[cfg_attr(
        all(target_os = "linux", not(test)),
        expect(dead_code, reason = "only Windows binds by WTS session and account")
    )]
    pub(crate) windows_account: Option<(String, String)>,
}

impl From<&ProcCredentials> for Caller {
    fn from(creds: &ProcCredentials) -> Self {
        Self {
            pid: u32::try_from(creds.pid()).ok().filter(|p| *p > 0),
            uid: creds.uid(),
            privileged: creds.is_privileged(),
            wts_session_id: creds.wts_session_id(),
            windows_account: creds.windows_account(),
        }
    }
}

/// A logind session, as the claim needs it.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogindSession {
    pub(crate) id: String,
    pub(crate) uid: u32,
    pub(crate) kind: String,
    pub(crate) class: String,
    pub(crate) remote: bool,
    pub(crate) state: String,
}

/// What the claim needs to know from logind and `/proc` on Linux.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, Default)]
pub(crate) struct LinuxFacts {
    /// The logind session the sign-in's PAM process runs in.
    pub(crate) record_session: Option<LogindSession>,
    /// The logind session the caller runs in, if any.
    pub(crate) caller_session: Option<String>,
    /// The uid whose systemd user manager (`user@<uid>.service`) the caller runs under, if any.
    pub(crate) caller_manager_uid: Option<u32>,
    /// Whether the caller descends from ak-sysd.
    pub(crate) caller_from_sysd: bool,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_may_claim(record: &SessionRecord, caller: &Caller, facts: &LinuxFacts) -> bool {
    let Some(session) = &facts.record_session else {
        return false;
    };
    let Some(uid) = caller.uid else {
        return false;
    };
    record.opened
        && record.pid.is_some()
        && record.wts_session_id.is_none()
        && uid != 0
        && uid == session.uid
        && session.class == "user"
        && matches!(session.kind.as_str(), "x11" | "wayland")
        && !session.remote
        && matches!(session.state.as_str(), "active" | "online")
        && (facts.caller_session.as_deref() == Some(session.id.as_str())
            || facts.caller_manager_uid == Some(session.uid)
            || facts.caller_from_sysd)
}

#[cfg(any(windows, test))]
pub(crate) fn windows_may_claim(record: &SessionRecord, caller: &Caller) -> bool {
    use crate::components::session::wts::{WtsUser, user_matches};

    let (Some(session_id), Some((domain, name))) =
        (record.wts_session_id, caller.windows_account.as_ref())
    else {
        return false;
    };
    record.opened
        && session_id != 0
        && !caller.privileged
        && caller.wts_session_id == Some(session_id)
        && user_matches(
            &record.username,
            &WtsUser {
                name: name.clone(),
                domain: domain.clone(),
            },
        )
}

/// The logind session in a `/proc/<pid>/cgroup`: the `session-<id>.scope` unit systemd
/// puts every process of a login session in.
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "only Linux reads /proc")
)]
pub(crate) fn parse_cgroup_session(cgroup: &str) -> Option<String> {
    cgroup.lines().find_map(|line| {
        let path = line.splitn(3, ':').nth(2)?;
        path.split('/').find_map(|unit| {
            let id = unit.strip_prefix("session-")?.strip_suffix(".scope")?;
            (!id.is_empty()).then(|| id.to_owned())
        })
    })
}

/// The uid of the systemd user manager in a `/proc/<pid>/cgroup`: the `user@<uid>.service` unit
/// that units started with `systemctl --user` / `systemd-run --user` run under.
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "only Linux reads /proc")
)]
pub(crate) fn parse_cgroup_manager_uid(cgroup: &str) -> Option<u32> {
    cgroup.lines().find_map(|line| {
        let path = line.splitn(3, ':').nth(2)?;
        path.split('/').find_map(|unit| {
            unit.strip_prefix("user@")?
                .strip_suffix(".service")?
                .parse()
                .ok()
        })
    })
}

/// The parent pid in a `/proc/<pid>/stat`. The command name in parentheses may contain
/// spaces and parentheses, so fields are counted from the last `)`.
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "only Linux reads /proc")
)]
pub(crate) fn parse_stat_ppid(stat: &str) -> Option<u32> {
    let (_, rest) = stat.rsplit_once(')')?;
    // state, then ppid
    rest.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    #![expect(clippy::same_name_method, reason = "generated by zbus::proxy")]

    use zbus::zvariant::OwnedObjectPath;

    use super::{
        LinuxFacts, LogindSession, parse_cgroup_manager_uid, parse_cgroup_session, parse_stat_ppid,
    };
    use crate::state::SessionRecord;

    /// How far up the process tree to look for ak-sysd. The desktop agent is
    /// sysd → sudo → agent; anything much deeper wasn't started by sysd for it.
    const MAX_ANCESTRY: usize = 8;

    #[zbus::proxy(
        interface = "org.freedesktop.login1.Manager",
        default_service = "org.freedesktop.login1",
        default_path = "/org/freedesktop/login1",
        gen_blocking = false
    )]
    trait LoginManager {
        fn get_session(&self, session_id: &str) -> zbus::Result<OwnedObjectPath>;
    }

    #[zbus::proxy(
        interface = "org.freedesktop.login1.Session",
        default_service = "org.freedesktop.login1",
        gen_blocking = false
    )]
    trait LoginSession {
        #[zbus(property)]
        fn id(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn user(&self) -> zbus::Result<(u32, OwnedObjectPath)>;
        #[zbus(property, name = "Type")]
        fn kind(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn class(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn remote(&self) -> zbus::Result<bool>;
        #[zbus(property)]
        fn state(&self) -> zbus::Result<String>;
    }

    fn cgroup_of_pid(pid: u32) -> Option<String> {
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()
    }

    fn session_of_pid(pid: u32) -> Option<String> {
        parse_cgroup_session(&cgroup_of_pid(pid)?)
    }

    fn descends_from(pid: u32, ancestor: u32) -> bool {
        let mut current = pid;
        for _ in 0..MAX_ANCESTRY {
            let Some(parent) = std::fs::read_to_string(format!("/proc/{current}/stat"))
                .ok()
                .as_deref()
                .and_then(parse_stat_ppid)
            else {
                return false;
            };
            if parent == ancestor {
                return true;
            }
            if parent <= 1 {
                return false;
            }
            current = parent;
        }
        false
    }

    async fn logind_session(id: &str) -> zbus::Result<LogindSession> {
        let conn = zbus::Connection::system().await?;
        let path = LoginManagerProxy::new(&conn).await?.get_session(id).await?;
        let session = LoginSessionProxy::builder(&conn)
            .path(path)?
            .build()
            .await?;
        Ok(LogindSession {
            id: session.id().await?,
            uid: session.user().await?.0,
            kind: session.kind().await?,
            class: session.class().await?,
            remote: session.remote().await?,
            state: session.state().await?,
        })
    }

    pub(crate) async fn facts(record: &SessionRecord, caller_pid: Option<u32>) -> LinuxFacts {
        let record_session = match record.pid.and_then(session_of_pid) {
            Some(id) => match logind_session(&id).await {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::debug!(session = id, "failed to query logind session: {e:?}");
                    None
                }
            },
            None => None,
        };
        LinuxFacts {
            record_session,
            caller_session: caller_pid.and_then(session_of_pid),
            caller_manager_uid: caller_pid
                .and_then(cgroup_of_pid)
                .as_deref()
                .and_then(parse_cgroup_manager_uid),
            caller_from_sysd: caller_pid.is_some_and(|pid| descends_from(pid, std::process::id())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> LogindSession {
        LogindSession {
            id: "3".to_owned(),
            uid: 1000,
            kind: "wayland".to_owned(),
            class: "user".to_owned(),
            remote: false,
            state: "active".to_owned(),
        }
    }

    fn linux_record() -> SessionRecord {
        SessionRecord {
            id: "r".to_owned(),
            username: "jens".to_owned(),
            opened: true,
            pid: Some(42),
            ..Default::default()
        }
    }

    fn linux_caller() -> Caller {
        Caller {
            pid: Some(4242),
            uid: Some(1000),
            ..Default::default()
        }
    }

    fn in_session() -> LinuxFacts {
        LinuxFacts {
            record_session: Some(session()),
            caller_session: Some("3".to_owned()),
            caller_manager_uid: None,
            caller_from_sysd: false,
        }
    }

    #[test]
    fn linux_same_user_in_session() {
        assert!(linux_may_claim(
            &linux_record(),
            &linux_caller(),
            &in_session()
        ));
    }

    #[test]
    fn linux_started_by_sysd() {
        let facts = LinuxFacts {
            caller_session: None,
            caller_from_sysd: true,
            ..in_session()
        };
        assert!(linux_may_claim(&linux_record(), &linux_caller(), &facts));
    }

    #[test]
    fn linux_under_user_manager() {
        let facts = LinuxFacts {
            caller_session: None,
            caller_manager_uid: Some(1000),
            ..in_session()
        };
        assert!(linux_may_claim(&linux_record(), &linux_caller(), &facts));
        // Another user's manager, e.g. the greeter's agent.
        let facts = LinuxFacts {
            caller_session: None,
            caller_manager_uid: Some(60582),
            ..in_session()
        };
        assert!(!linux_may_claim(&linux_record(), &linux_caller(), &facts));
    }

    #[test]
    fn linux_other_session_of_same_user() {
        let facts = LinuxFacts {
            caller_session: Some("4".to_owned()),
            ..in_session()
        };
        assert!(!linux_may_claim(&linux_record(), &linux_caller(), &facts));
        let facts = LinuxFacts {
            caller_session: None,
            ..in_session()
        };
        assert!(!linux_may_claim(&linux_record(), &linux_caller(), &facts));
    }

    #[test]
    fn linux_other_user() {
        let caller = Caller {
            uid: Some(1001),
            ..linux_caller()
        };
        assert!(!linux_may_claim(&linux_record(), &caller, &in_session()));
        let root = Caller {
            uid: Some(0),
            ..linux_caller()
        };
        let facts = LinuxFacts {
            record_session: Some(LogindSession {
                uid: 0,
                ..session()
            }),
            ..in_session()
        };
        assert!(!linux_may_claim(&linux_record(), &root, &facts));
    }

    #[test]
    fn linux_not_a_local_graphical_session() {
        for s in [
            LogindSession {
                kind: "tty".to_owned(),
                ..session()
            },
            LogindSession {
                remote: true,
                ..session()
            },
            LogindSession {
                class: "greeter".to_owned(),
                ..session()
            },
            LogindSession {
                state: "closing".to_owned(),
                ..session()
            },
        ] {
            let facts = LinuxFacts {
                record_session: Some(s.clone()),
                ..in_session()
            };
            assert!(
                !linux_may_claim(&linux_record(), &linux_caller(), &facts),
                "{s:?}"
            );
        }
    }

    #[test]
    fn linux_record_not_opened_or_session_unknown() {
        let record = SessionRecord {
            opened: false,
            ..linux_record()
        };
        assert!(!linux_may_claim(&record, &linux_caller(), &in_session()));
        let facts = LinuxFacts {
            record_session: None,
            ..in_session()
        };
        assert!(!linux_may_claim(&linux_record(), &linux_caller(), &facts));
        let windows = SessionRecord {
            wts_session_id: Some(2),
            ..linux_record()
        };
        assert!(!linux_may_claim(&windows, &linux_caller(), &in_session()));
    }

    fn windows_record() -> SessionRecord {
        SessionRecord {
            id: "w".to_owned(),
            username: "jens".to_owned(),
            opened: true,
            wts_session_id: Some(2),
            ..Default::default()
        }
    }

    fn windows_caller() -> Caller {
        Caller {
            wts_session_id: Some(2),
            windows_account: Some(("DESKTOP-1".to_owned(), "Jens".to_owned())),
            ..Default::default()
        }
    }

    #[test]
    fn windows_same_account_in_session() {
        assert!(windows_may_claim(&windows_record(), &windows_caller()));
    }

    #[test]
    fn windows_refusals() {
        let other_session = Caller {
            wts_session_id: Some(3),
            ..windows_caller()
        };
        let other_account = Caller {
            windows_account: Some(("DESKTOP-1".to_owned(), "eve".to_owned())),
            ..windows_caller()
        };
        let system = Caller {
            privileged: true,
            ..windows_caller()
        };
        let unknown = Caller {
            windows_account: None,
            ..windows_caller()
        };
        for caller in [other_session, other_account, system, unknown] {
            assert!(!windows_may_claim(&windows_record(), &caller), "{caller:?}");
        }
        let unopened = SessionRecord {
            opened: false,
            ..windows_record()
        };
        assert!(!windows_may_claim(&unopened, &windows_caller()));
        let linux = SessionRecord {
            wts_session_id: None,
            ..windows_record()
        };
        assert!(!windows_may_claim(&linux, &windows_caller()));
    }

    #[test]
    fn cgroup_session() {
        assert_eq!(
            parse_cgroup_session("0::/user.slice/user-1000.slice/session-3.scope\n").as_deref(),
            Some("3")
        );
        assert_eq!(
            parse_cgroup_session("0::/user.slice/user-1000.slice/session-c2.scope").as_deref(),
            Some("c2")
        );
        assert_eq!(
            parse_cgroup_session("0::/system.slice/ak-sysd.service"),
            None
        );
        assert_eq!(
            parse_cgroup_session(
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/foo.scope"
            ),
            None
        );
    }

    #[test]
    fn cgroup_manager_uid() {
        assert_eq!(
            parse_cgroup_manager_uid(
                "0::/user.slice/user-2028.slice/user@2028.service/app.slice/ak-agent-desktop-32.\
                 service\n"
            ),
            Some(2028)
        );
        assert_eq!(
            parse_cgroup_manager_uid("0::/user.slice/user-1000.slice/session-3.scope"),
            None
        );
        assert_eq!(
            parse_cgroup_manager_uid("0::/system.slice/ak-sysd.service"),
            None
        );
    }

    #[test]
    fn stat_ppid() {
        assert_eq!(
            parse_stat_ppid("4242 (ak-agent (x) y) S 4200 4242 4242 0 -1"),
            Some(4200)
        );
        assert_eq!(parse_stat_ppid("garbage"), None);
    }
}
