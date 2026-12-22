//! Creates a user's missing home directory when their session opens. ak-pam waits for
//! the session to be opened, so the directory exists before the login changes into it.

use std::{path::Path, process::Command};

use ak_platform::generated::sys_directory::{
    GetRequest, User, system_directory_server::SystemDirectory as _,
};
use eyre::{Result, WrapErr as _, bail};
use tonic::Request;

use crate::components::{Component as _, SysdContext, directory::DirectoryComponent};

/// Part of Linux-PAM: copies `/etc/skel` and hands it to the user.
const HELPER: &str = "/usr/sbin/mkhomedir_helper";
/// Only the user can read their home directory.
const UMASK: &str = "0077";

/// Returns whether it was missing and is there now. Best effort: without a home directory
/// the login still works, just from `/`.
pub(super) async fn ensure(ctx: &SysdContext, username: &str) -> bool {
    if !ctx.cfg.read().await.accounts.create_home {
        return false;
    }
    let Some(directory) = ctx
        .registry
        .get::<DirectoryComponent>(DirectoryComponent::id())
    else {
        return false;
    };
    let request = Request::new(GetRequest {
        id: None,
        name: Some(username.to_owned()),
    });
    // Only authentik's own users: a local user's home is the admin's business.
    let Ok(user) = directory.get_user(request).await else {
        tracing::debug!(username, "not a directory user, not creating a home");
        return false;
    };
    let user = user.into_inner();
    let name = user.name.clone();
    // The helper resolves the user through NSS, which asks this process: it must not
    // block the runtime.
    match tokio::task::spawn_blocking(move || create(HELPER, &user)).await {
        Ok(Ok(true)) => {
            tracing::info!(user = name, "created home directory");
            return true;
        }
        Ok(Ok(false)) => {}
        Ok(Err(e)) => tracing::warn!(user = name, "failed to create home directory: {e:?}"),
        Err(e) => tracing::warn!(user = name, "home directory task failed: {e:?}"),
    }
    false
}

/// Returns whether the home directory had to be created.
fn create(helper: &str, user: &User) -> Result<bool> {
    let home = Path::new(&user.homedir);
    if home
        .try_exists()
        .wrap_err("failed to check the home directory")?
    {
        return Ok(false);
    }
    let output = Command::new(helper)
        .args([user.name.as_str(), UMASK])
        .output()
        .wrap_err_with(|| format!("failed to run {helper}"))?;
    if !output.status.success() {
        bail!(
            "{helper} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(homedir: &Path) -> User {
        User {
            name: "alice".to_owned(),
            homedir: homedir.to_string_lossy().into_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn existing_home_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!create("/nonexistent", &user(dir.path())).unwrap());
    }

    #[test]
    fn missing_home_runs_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("alice");
        assert!(create("/bin/true", &user(&home)).unwrap());
        assert!(create("/bin/false", &user(&home)).is_err());
        assert!(create("/nonexistent", &user(&home)).is_err());
    }
}
