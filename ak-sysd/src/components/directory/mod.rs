use std::{collections::HashMap, hash::BuildHasher, sync::Arc, time::Duration};

use ak_platform::{
    generated::sys_directory::{
        GetRequest, Group, Groups, User, Users,
        system_directory_server::{SystemDirectory, SystemDirectoryServer},
    },
    paths::SysdSocketID,
};
use eyre::Result;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tonic::{Request, Response, Status};

use crate::components::{Component, SysdContext};
pub mod groups;
pub mod users;

const DEFAULT_REFRESH_INTERVAL_SECS: u64 = 30 * 60;
pub const PAGE_SIZE: i32 = 100;

/// Users and groups for `domain` were refreshed from the API.
#[derive(Clone, Debug)]
pub struct DirectoryFetched {
    pub domain: String,
}

pub struct DirectoryComponent {
    ctx: SysdContext,
    users: Arc<RwLock<Vec<User>>>,
    /// authentik usernames by uid, as [`User::name`] may be a cleaned version.
    usernames: Arc<RwLock<HashMap<u32, String>>>,
    groups: Arc<RwLock<Vec<Group>>>,
    nss_uid_offset: i32,
    nss_gid_offset: i32,
}

impl DirectoryComponent {
    pub fn new(ctx: SysdContext) -> Self {
        Self {
            ctx,
            users: Arc::new(RwLock::new(vec![])),
            usernames: Arc::default(),
            groups: Arc::new(RwLock::new(vec![])),
            nss_uid_offset: 10000,
            nss_gid_offset: 10000,
        }
    }
}

/// uids/gids below this are system accounts (root, sudo, adm, ...). Directory
/// entries (e.g. via a `uidNumber` attribute) must never map onto them.
const MIN_ID: u32 = 1000;

/// Distinct authentik users can map to the same Unix name (`clean_name` folds
/// case and `@`, `/`, `:`) or the same uid (`uidNumber`). Serving either would
/// hand one user the other's account, so every user involved is left out.
fn drop_ambiguous_users(users: Vec<User>) -> Vec<User> {
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut uids: HashMap<u32, usize> = HashMap::new();
    for u in &users {
        *names.entry(u.name.clone()).or_default() += 1;
        *uids.entry(u.uid).or_default() += 1;
    }
    users
        .into_iter()
        .filter(|u| {
            let ok = names.get(&u.name) == Some(&1) && uids.get(&u.uid) == Some(&1);
            if !ok {
                tracing::error!(
                    user = u.name,
                    uid = u.uid,
                    "skipping user: name or uid is shared with another user"
                );
            }
            ok
        })
        .collect()
}

pub fn attr_number<S: BuildHasher>(
    attrs: &Option<HashMap<String, serde_json::Value, S>>,
    key: &str,
) -> Option<u32> {
    attrs.as_ref()?.get(key)?.as_str()?.parse().ok()
}

impl DirectoryComponent {
    async fn fetch(&mut self) -> Result<()> {
        tracing::info!("Fetching users & groups");
        let domain = self.ctx.domains.active().await?;
        self.nss_uid_offset = domain
            .remote
            .read()
            .await
            .as_ref()
            .map_or(10_000_i32, |r| r.nss_uid_offset);
        self.nss_gid_offset = domain
            .remote
            .read()
            .await
            .as_ref()
            .map_or(10_000_i32, |r| r.nss_gid_offset);

        let raw_users = self.fetch_all_users(&domain.api).await?;
        let raw_groups = self.fetch_all_groups(&domain.api).await?;

        let mut users = drop_ambiguous_users(
            raw_users
                .iter()
                .map(|u| self.convert_user(u))
                .filter(|u| {
                    let ok = u.uid >= MIN_ID && u.gid >= MIN_ID;
                    if !ok {
                        tracing::warn!(
                            user = u.name,
                            uid = u.uid,
                            gid = u.gid,
                            "skipping user with uid/gid in the system range"
                        );
                    }
                    ok
                })
                .collect(),
        );
        users.sort_by_key(|u| u.uid);

        let by_pk = raw_groups.iter().map(|g| (g.pk, g)).collect();
        let mut groups: Vec<Group> = raw_groups
            .iter()
            .map(|g| self.convert_group(g, &by_pk))
            .filter(|g| {
                let ok = g.gid >= MIN_ID;
                if !ok {
                    tracing::warn!(
                        group = g.name,
                        gid = g.gid,
                        "skipping group with gid in the system range"
                    );
                }
                ok
            })
            .collect();
        // Each user's synthetic primary group.
        groups.extend(users.iter().map(|u| Group {
            name: u.name.clone(),
            gid: u.gid,
            members: vec![],
            passwd: "x".to_owned(),
        }));
        groups.sort_by_key(|g| g.gid);

        tracing::info!("Successfully fetched {} users", users.len());
        tracing::info!("Successfully fetched {} groups", groups.len());
        *self.usernames.write().await = raw_users
            .iter()
            .map(|u| (self.user_uid(u), u.username.clone()))
            .collect();
        *self.users.write().await = users;
        *self.groups.write().await = groups;

        self.ctx.events.dispatch(DirectoryFetched {
            domain: domain.cfg.domain.clone(),
        });
        Ok(())
    }

    /// The user called `name` here or in authentik, and their authentik username.
    #[cfg_attr(
        not(any(target_os = "linux", test)),
        expect(dead_code, reason = "only Linux serves these users")
    )]
    pub(crate) async fn find_with_username(&self, name: &str) -> Option<(User, String)> {
        let cleaned = self.clean_name(name);
        let users = self.users.read().await;
        let user = users.iter().find(|u| u.name == cleaned)?;
        let username = self.usernames.read().await.get(&user.uid)?.clone();
        Some((user.clone(), username))
    }

    /// NSS-safe username cleaning, mirroring Go's `cleanName`
    /// (`pkg/agent_system/directory/user.go`): names already matching
    /// `^[a-z][-a-z0-9_]*\$?$` are returned verbatim; otherwise the name is
    /// lowercased and `@`, `/`, `:` are replaced with `-`. No other characters
    /// (e.g. `.`) are stripped, so distinct usernames stay distinct.
    pub fn clean_name(&self, name: &str) -> String {
        fn is_already_clean(name: &str) -> bool {
            let mut chars = name.chars();
            let Some(first) = chars.next() else {
                return false;
            };
            if !first.is_ascii_lowercase() {
                return false;
            }
            // Optional single trailing `$` (Go's regexp allows it).
            let body = name.strip_suffix('$').unwrap_or(name);
            body.chars()
                .skip(1)
                .all(|c| c == '-' || c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
        }
        /// libnss marshals these strings with `CString::new(..).expect(..)`
        /// (libnss 0.9.0 `interop.rs`), which panics inside an `extern "C"` NSS entry
        /// point — aborting whatever called us, i.e. sshd or login — if a field contains
        /// an interior NUL. Directory data is remote-controlled, so strip NULs before
        /// they get that far.
        fn nss_safe(s: String) -> String {
            if s.contains('\0') {
                tracing::warn!("stripping NUL byte(s) from directory field");
                s.replace('\0', "")
            } else {
                s
            }
        }
        if is_already_clean(name) {
            return nss_safe(name.to_owned());
        }
        nss_safe(name.to_lowercase().replace(['@', '/', ':'], "-"))
    }
}

#[tonic::async_trait]
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Component for DirectoryComponent {
    fn id() -> &'static str {
        "directory"
    }

    async fn start(&self, cancel: CancellationToken) -> Result<()> {
        let ctx = self.ctx.clone();
        let users = Arc::clone(&self.users);
        let usernames = Arc::clone(&self.usernames);
        let groups = Arc::clone(&self.groups);
        let nss_uid_offset = self.nss_uid_offset;
        let nss_gid_offset = self.nss_gid_offset;
        tokio::spawn(async move {
            let mut this = Self {
                ctx: ctx.clone(),
                users,
                usernames,
                groups,
                nss_uid_offset,
                nss_gid_offset,
            };
            loop {
                if let Err(e) = this.fetch().await {
                    tracing::warn!("directory fetch failed: {e:?}");
                }
                let jitter = rand::random::<u64>() % 30;
                let delay = ctx
                    .domains
                    .min_refresh_interval()
                    .await
                    .unwrap_or(DEFAULT_REFRESH_INTERVAL_SECS)
                    + jitter;
                tracing::info!(delay, "Waiting seconds before next fetch...");
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(delay)) => {}
                    () = cancel.cancelled() => return,
                }
            }
        });
        Ok(())
    }

    fn register(self: Arc<Self>, socket: SysdSocketID, routes: &mut tonic::service::RoutesBuilder) {
        if matches!(socket, SysdSocketID::Default) {
            routes.add_service(SystemDirectoryServer::from_arc(self));
        }
    }
}

#[tonic::async_trait]
impl SystemDirectory for DirectoryComponent {
    async fn list_users(&self, _request: Request<()>) -> Result<Response<Users>, Status> {
        Ok(Response::new(Users {
            users: self.users.read().await.clone(),
        }))
    }

    async fn get_user(&self, request: Request<GetRequest>) -> Result<Response<User>, Status> {
        let req = request.into_inner();
        let cleaned = req.name.as_ref().map(|n| self.clean_name(n));
        let users = self.users.read().await;
        let found = users
            .iter()
            .find(|u| Some(u.uid) == req.id || Some(&u.name) == cleaned.as_ref());
        found
            .cloned()
            .map(Response::new)
            .ok_or_else(|| Status::not_found("user not found"))
    }

    async fn list_groups(&self, _request: Request<()>) -> Result<Response<Groups>, Status> {
        Ok(Response::new(Groups {
            groups: self.groups.read().await.clone(),
        }))
    }

    async fn get_group(&self, request: Request<GetRequest>) -> Result<Response<Group>, Status> {
        let req = request.into_inner();
        let cleaned = req.name.as_ref().map(|n| self.clean_name(n));
        let groups = self.groups.read().await;
        let found = groups
            .iter()
            .find(|g| Some(g.gid) == req.id || Some(&g.name) == cleaned.as_ref());
        found
            .cloned()
            .map(Response::new)
            .ok_or_else(|| Status::not_found("group not found"))
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::context::testutils::test_context;

    /// clean_name must match Go's cleanName: already-clean names pass through
    /// verbatim, `@`/`/`/`:` become `-`, and nothing else (e.g. `.`) is stripped
    /// — so distinct usernames stay distinct.
    #[tokio::test]
    async fn clean_name_matches_go() {
        let dir = DirectoryComponent::new(test_context().await);
        assert_eq!(dir.clean_name("johndoe"), "johndoe");
        assert_eq!(dir.clean_name("john.doe"), "john.doe");
        assert_ne!(dir.clean_name("john.doe"), dir.clean_name("johndoe"));
        assert_eq!(dir.clean_name("Jens"), "jens");
        assert_eq!(dir.clean_name("jens@corp"), "jens-corp");
        assert_eq!(dir.clean_name("a/b"), "a-b");
        assert_eq!(dir.clean_name("svc$"), "svc$");
    }

    #[tokio::test]
    async fn users_are_found_with_their_authentik_username() {
        let dir = DirectoryComponent::new(test_context().await);
        *dir.users.write().await = vec![user("jens-corp", 10001)];
        *dir.usernames.write().await = HashMap::from([(10001, "Jens@corp".to_owned())]);
        for name in ["jens-corp", "Jens@corp"] {
            let (user, username) = dir.find_with_username(name).await.unwrap();
            assert_eq!((user.uid, username.as_str()), (10001, "Jens@corp"));
        }
        assert!(dir.find_with_username("alice").await.is_none());
    }

    fn user(name: &str, uid: u32) -> User {
        User {
            name: name.to_string(),
            uid,
            gid: uid,
            ..Default::default()
        }
    }

    #[test]
    fn ambiguous_users_are_dropped() {
        let users = drop_ambiguous_users(vec![
            user("alice", 10001),
            user("alice", 10002), // e.g. authentik "Alice"
            user("bob", 10003),
            user("carol", 10003), // shared uidNumber
            user("dave", 10004),
        ]);
        let names: Vec<_> = users.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["dave"]);
    }
}
