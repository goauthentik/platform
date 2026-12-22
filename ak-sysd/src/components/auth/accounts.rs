//! What the Windows credential provider needs to create a local account for someone who
//! signed in with authentik but has none on this device yet.

use ak_platform::{
    generated::sys_auth::{NewAccountRequest, NewAccountResponse},
    net::server::creds::ProcCredentials,
};
use authentik_client::{
    apis::{configuration::Configuration, core_api::core_users_list},
    models::User,
};
use eyre::Result;
use tonic::{Request, Response, Status};

use crate::{components::auth::AuthComponent, util::to_status};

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
        Ok(Response::new(NewAccountResponse { name: user.name }))
    }
}

#[cfg(test)]
mod tests {
    use authentik_client::models::{PaginatedUserList, Pagination};
    use httptest::{Expectation, Server, matchers::*, responders::json_encoded};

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
