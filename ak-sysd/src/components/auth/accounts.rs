//! What the Windows credential provider needs to create a local account for someone who
//! signed in with authentik but has none on this device yet.

use std::time::Duration;

use ak_platform::{
    generated::sys_auth::{NewAccountRequest, NewAccountResponse},
    http::{ReqwestResponseError as _, client_builder},
    net::server::creds::ProcCredentials,
};
use authentik_client::{
    apis::{configuration::Configuration, core_api::core_users_list},
    models::User,
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use eyre::{OptionExt as _, Result, ensure};
use tonic::{Request, Response, Status};

use crate::{components::auth::AuthComponent, util::to_status};

/// Signing in waits for the picture, so give up early.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PICTURE_SIZE: usize = 1024 * 1024;

/// The active user called exactly `username`.
async fn find_user(api: &Configuration, username: &str) -> Result<Option<User>> {
    let users = core_users_list(
        api,
        None,
        None,
        None,
        None,
        None,
        None, // date_joined..groups_by_pk
        Some(false),
        Some(false),
        Some(true), // include_groups, include_roles, is_active
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None, // is_superuser..last_updated__lt
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None, // name..type
        Some(username),
        None, // uuid
    )
    .await
    .map_err(|e| eyre::eyre!("core_users_list failed: {e}"))?;
    Ok(users.results.into_iter().find(|u| u.username == username))
}

/// Whether Windows can show `data` as an account picture. authentik's generated avatars
/// are SVGs, which it can't.
fn is_supported_picture(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n") || data.starts_with(b"\xff\xd8\xff")
}

/// The picture behind a user's `avatar`: a data URI or an HTTP(S) URL, which can be on
/// another host, so it's fetched without credentials.
async fn fetch_picture(avatar: &str) -> Result<Vec<u8>> {
    let picture = if let Some(uri) = avatar.strip_prefix("data:") {
        let (_, data) = uri
            .split_once(";base64,")
            .ok_or_eyre("not a base64 data URI")?;
        BASE64_STANDARD.decode(data)?
    } else {
        let mut res = client_builder()
            .timeout(PICTURE_TIMEOUT)
            .build()?
            .get(avatar)
            .send()
            .await?
            .error_with_response()
            .await?;
        let mut data = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            ensure!(
                data.len() + chunk.len() <= MAX_PICTURE_SIZE,
                "picture is too large"
            );
            data.extend_from_slice(&chunk);
        }
        data
    };
    ensure!(picture.len() <= MAX_PICTURE_SIZE, "picture is too large");
    ensure!(is_supported_picture(&picture), "not a PNG or JPEG");
    Ok(picture)
}

impl AuthComponent {
    pub(super) async fn new_account_details(
        &self,
        request: Request<NewAccountRequest>,
    ) -> Result<Response<NewAccountResponse>, Status> {
        if !request
            .extensions()
            .get::<ProcCredentials>()
            .is_some_and(ProcCredentials::is_privileged)
        {
            return Err(Status::permission_denied("only for root or SYSTEM"));
        }
        if !self.ctx.cfg.read().await.accounts.create_account {
            return Err(Status::failed_precondition(
                "creating accounts is turned off (accounts.create_account)",
            ));
        }
        let domain = self.ctx.domains.active().await.map_err(to_status)?;
        let user = find_user(&domain.api, &request.into_inner().username)
            .await
            .map_err(to_status)?
            .ok_or_else(|| Status::not_found("user not found"))?;
        let picture = fetch_picture(&user.avatar).await.unwrap_or_else(|e| {
            tracing::debug!("not using the user's picture: {e:?}");
            Vec::new()
        });
        Ok(Response::new(NewAccountResponse {
            name: user.name,
            picture,
        }))
    }
}

#[cfg(test)]
mod tests {
    use authentik_client::models::{PaginatedUserList, Pagination};
    use httptest::{
        Expectation, Server,
        matchers::*,
        responders::{json_encoded, status_code},
    };

    use super::*;
    use crate::context::testutils::test_context;

    #[tokio::test]
    async fn finds_only_the_exact_username() {
        let server = Server::run();
        let user = |name: &str| User {
            username: name.to_owned(),
            name: format!("{name} display"),
            ..Default::default()
        };
        server.expect(
            Expectation::matching(all_of![
                request::method_path("GET", "/core/users/"),
                request::query(url_decoded(contains(("is_active", "true")))),
            ])
            .times(2)
            .respond_with(json_encoded(PaginatedUserList {
                pagination: Pagination::default(),
                results: vec![user("Alice"), user("alice")],
                ..Default::default()
            })),
        );
        let api = Configuration {
            base_path: server.url_str("").trim_end_matches('/').to_owned(),
            ..Default::default()
        };

        let found = find_user(&api, "alice").await.unwrap().unwrap();
        assert_eq!(found.name, "alice display");
        assert!(find_user(&api, "bob").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn only_pictures_windows_can_show_are_used() {
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";
        let server = Server::run();
        for (path, body) in [
            ("/png", PNG.to_vec()),
            ("/html", b"<html>".to_vec()),
            ("/large", {
                let mut large = PNG.to_vec();
                large.resize(MAX_PICTURE_SIZE + 1, 0);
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

        assert_eq!(fetch_picture(&server.url_str("/png")).await.unwrap(), PNG);
        let uri = format!("data:image/png;base64,{}", BASE64_STANDARD.encode(PNG));
        assert_eq!(fetch_picture(&uri).await.unwrap(), PNG);

        for avatar in [
            &server.url_str("/html"),
            &server.url_str("/large"),
            &server.url_str("/missing"),
            "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
            "/static/dist/assets/images/user_default.png",
            "",
        ] {
            assert!(fetch_picture(avatar).await.is_err(), "{avatar}");
        }
    }

    #[tokio::test]
    async fn unprivileged_callers_are_refused() {
        let auth = AuthComponent::new(test_context().await);
        let err = auth
            .new_account_details(Request::new(NewAccountRequest {
                username: "alice".to_owned(),
            }))
            .await
            .unwrap_err();
        assert_eq!(err.code(), tonic::Code::PermissionDenied);
    }
}
