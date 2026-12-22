//! Shows a user's authentik avatar as the picture of their local account.
//!
//! Runs in the background once a session has opened, so a slow or broken avatar can't hold
//! up the sign-in. A picture that didn't come from here is the user's (or admin's) own
//! choice and is never replaced.

use std::time::Duration;

use ak_platform::http::{ReqwestResponseError as _, client_builder};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use eyre::{OptionExt as _, Result, ensure};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// For everything, including asking other services about the current picture.
#[cfg(any(target_os = "linux", windows))]
const UPDATE_TIMEOUT: Duration = Duration::from_secs(30);
/// Also the most `AccountsService` accepts.
const MAX_SIZE: usize = 1024 * 1024;

/// The picture an account has now.
#[derive(Debug, PartialEq, Eq)]
enum Current {
    None,
    /// Set by an earlier sign-in.
    Ours(Vec<u8>),
    /// Set by someone else.
    Other,
}

/// The picture of one local account.
#[tonic::async_trait]
trait AccountPicture {
    async fn current(&self) -> Result<Current>;
    /// `picture` is a PNG or JPEG of at most [`MAX_SIZE`].
    async fn set(&self, picture: &[u8]) -> Result<()>;
}

/// Returns whether the picture changed. `avatar` is only awaited if it can be used.
async fn update(
    account: &(impl AccountPicture + Sync),
    avatar: impl Future<Output = Result<Vec<u8>>>,
) -> Result<bool> {
    let current = account.current().await?;
    if current == Current::Other {
        return Ok(false);
    }
    let picture = avatar.await?;
    if current == Current::Ours(picture.clone()) {
        return Ok(false);
    }
    account.set(&picture).await?;
    Ok(true)
}

/// Whether every platform can show `data`. authentik's generated avatars are SVGs, which
/// Windows can't.
fn is_supported(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n") || data.starts_with(b"\xff\xd8\xff")
}

/// The picture behind a user's `avatar`: a data URI or an HTTP(S) URL, which can be on
/// another host, so it's fetched without credentials.
async fn fetch(avatar: &str) -> Result<Vec<u8>> {
    let picture = if let Some(uri) = avatar.strip_prefix("data:") {
        let (_, data) = uri
            .split_once(";base64,")
            .ok_or_eyre("not a base64 data URI")?;
        BASE64_STANDARD.decode(data)?
    } else {
        let mut res = client_builder()
            .timeout(FETCH_TIMEOUT)
            .build()?
            .get(avatar)
            .send()
            .await?
            .error_with_response()
            .await?;
        let mut data = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            ensure!(data.len() + chunk.len() <= MAX_SIZE, "picture is too large");
            data.extend_from_slice(&chunk);
        }
        data
    };
    ensure!(picture.len() <= MAX_SIZE, "picture is too large");
    ensure!(is_supported(&picture), "not a PNG or JPEG");
    Ok(picture)
}

#[cfg(any(target_os = "linux", windows))]
mod background {
    use eyre::{OptionExt as _, Result};

    #[cfg(target_os = "linux")]
    use super::linux::Account;
    #[cfg(windows)]
    use super::windows::Account;
    use super::{UPDATE_TIMEOUT, fetch, update};
    use crate::components::{SysdContext, auth::accounts::find_user};

    async fn run(ctx: &SysdContext, username: &str, account: &Account) -> Result<bool> {
        let avatar = async {
            let domain = ctx.domains.active().await?;
            let user = find_user(&domain.api, username)
                .await?
                .ok_or_eyre("user not found")?;
            fetch(&user.avatar).await
        };
        update(account, avatar).await
    }

    fn spawn(ctx: &SysdContext, username: String, account: Account) {
        let ctx = ctx.clone();
        tokio::spawn(async move {
            match tokio::time::timeout(UPDATE_TIMEOUT, run(&ctx, &username, &account)).await {
                Ok(Ok(true)) => tracing::info!(user = username, "updated profile picture"),
                Ok(Ok(false)) => tracing::debug!(user = username, "kept profile picture"),
                Ok(Err(e)) => {
                    tracing::info!(user = username, "not setting a profile picture: {e:?}");
                }
                Err(_) => tracing::warn!(user = username, "setting the profile picture timed out"),
            }
        });
    }

    /// `username` just signed in; `new` if that created their home directory.
    #[cfg(target_os = "linux")]
    pub(in crate::components::session) async fn signed_in(
        ctx: &SysdContext,
        username: &str,
        new: bool,
    ) {
        use crate::components::{Component as _, directory::DirectoryComponent};

        if !ctx
            .cfg
            .read()
            .await
            .accounts
            .profile_picture
            .applies_to(new)
        {
            return;
        }
        let Some(directory) = ctx
            .registry
            .get::<DirectoryComponent>(DirectoryComponent::id())
        else {
            return;
        };
        // Only authentik's own users, like for home directories.
        let Some((user, username)) = directory.find_with_username(username).await else {
            tracing::debug!(username, "not a directory user, not setting a picture");
            return;
        };
        spawn(ctx, username, Account::new(&user));
    }

    /// The sign-in `record_id` just logged on to or unlocked `session_id`.
    #[cfg(windows)]
    pub(in crate::components::session) async fn signed_in(
        ctx: &SysdContext,
        record_id: &str,
        session_id: u32,
    ) {
        use crate::components::{Component as _, auth::AuthComponent};

        let username = match ctx.state.sessions().get(record_id).await {
            Ok(Some(record)) => record.username,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("failed to look up session: {e:?}");
                return;
            }
        };
        let new = ctx
            .registry
            .get::<AuthComponent>(AuthComponent::id())
            .is_some_and(|auth| auth.take_new_account(&username));
        if !ctx
            .cfg
            .read()
            .await
            .accounts
            .profile_picture
            .applies_to(new)
        {
            return;
        }
        match Account::of_session(session_id) {
            Ok(account) => spawn(ctx, username, account),
            Err(e) => tracing::info!(user = username, "not setting a profile picture: {e:?}"),
        }
    }
}
#[cfg(any(target_os = "linux", windows))]
pub(super) use background::signed_in;

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use httptest::{Expectation, Server, matchers::*, responders::status_code};

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    struct Fake {
        current: Mutex<Option<Current>>,
        set: Mutex<Vec<Vec<u8>>>,
    }

    #[tonic::async_trait]
    impl AccountPicture for Fake {
        async fn current(&self) -> Result<Current> {
            self.current.lock().unwrap().take().ok_or_eyre("no answer")
        }

        async fn set(&self, picture: &[u8]) -> Result<()> {
            self.set.lock().unwrap().push(picture.to_vec());
            Ok(())
        }
    }

    fn fake(current: Option<Current>) -> Fake {
        Fake {
            current: Mutex::new(current),
            set: Mutex::default(),
        }
    }

    #[tokio::test]
    async fn only_missing_or_own_pictures_are_set() {
        for (current, changes) in [
            (Current::None, true),
            (Current::Ours(b"old".to_vec()), true),
            (Current::Ours(PNG.to_vec()), false),
        ] {
            let account = fake(Some(current));
            let changed = update(&account, async { Ok(PNG.to_vec()) }).await.unwrap();
            assert_eq!(changed, changes);
            assert_eq!(account.set.lock().unwrap().len(), usize::from(changes));
        }
    }

    #[tokio::test]
    async fn avatar_is_not_fetched_when_it_cannot_be_used() {
        let account = fake(Some(Current::Other));
        assert!(!update(&account, async { panic!("fetched") }).await.unwrap());
        assert!(
            update(&fake(None), async { panic!("fetched") })
                .await
                .is_err()
        );
        assert!(account.set.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn broken_avatar_keeps_the_picture() {
        let account = fake(Some(Current::Ours(PNG.to_vec())));
        let avatar = async { Err(eyre::eyre!("not found")) };
        assert!(update(&account, avatar).await.is_err());
        assert!(account.set.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn only_supported_pictures_are_used() {
        let server = Server::run();
        for (path, body) in [
            ("/png", PNG.to_vec()),
            ("/html", b"<html>".to_vec()),
            ("/large", {
                let mut large = PNG.to_vec();
                large.resize(MAX_SIZE + 1, 0);
                large
            }),
        ] {
            server.expect(
                Expectation::matching(request::method_path("GET", path))
                    .respond_with(status_code(200).body(body)),
            );
        }
        server.expect(
            Expectation::matching(request::method_path("GET", "/missing"))
                .respond_with(status_code(404)),
        );

        assert_eq!(fetch(&server.url_str("/png")).await.unwrap(), PNG);
        let uri = format!("data:image/png;base64,{}", BASE64_STANDARD.encode(PNG));
        assert_eq!(fetch(&uri).await.unwrap(), PNG);

        for avatar in [
            &server.url_str("/html"),
            &server.url_str("/large"),
            &server.url_str("/missing"),
            "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
            "/static/dist/assets/images/user_default.png",
            "",
        ] {
            assert!(fetch(avatar).await.is_err(), "{avatar}");
        }
    }
}
