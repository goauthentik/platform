use std::collections::{HashMap, HashSet};

use ak_platform::generated::sys_directory::Group;
use authentik_client::{apis::configuration::Configuration, models};
use eyre::Result;
use uuid::Uuid;

use crate::components::directory::{DirectoryComponent, PAGE_SIZE, attr_number};

impl DirectoryComponent {
    /// Members of child groups are members of their parents in authentik, so include every
    /// descendant's users. `all` maps every fetched group by pk.
    pub fn convert_group(
        &self,
        raw_group: &models::Group,
        all: &HashMap<Uuid, &models::Group>,
    ) -> Group {
        let mut members = vec![];
        let mut seen_users = HashSet::new();
        let mut seen_groups = HashSet::new();
        let mut pending = vec![raw_group];
        while let Some(g) = pending.pop() {
            // Group hierarchies aren't guaranteed to be acyclic.
            if !seen_groups.insert(g.pk) {
                continue;
            }
            for u in g.users_obj.iter().flatten() {
                if seen_users.insert(u.pk) {
                    members.push(self.clean_name(&u.username));
                }
            }
            pending.extend(g.children.iter().filter_map(|c| all.get(c).copied()));
        }
        Group {
            name: self.clean_name(&raw_group.name),
            gid: self.group_gid(raw_group),
            members,
            passwd: "x".to_owned(),
        }
    }

    pub fn group_gid(&self, g: &models::Group) -> u32 {
        attr_number(&g.attributes, "gidNumber")
            .unwrap_or_else(|| (self.nss_gid_offset + g.num_pk).cast_unsigned())
    }

    #[tracing::instrument(skip_all)]
    pub async fn fetch_all_groups(&self, api: &Configuration) -> Result<Vec<models::Group>> {
        let mut all = vec![];
        let mut page = 1_i32;
        loop {
            let res = authentik_client::apis::core_api::core_groups_list(
                api,
                None,
                None,
                None,
                Some(true),
                None,
                None,
                None,
                None,
                None,
                Some(page),
                Some(PAGE_SIZE),
                None,
            )
            .await
            .map_err(|e| eyre::eyre!("core_groups_list failed: {e}"))?;
            all.extend(res.results);
            if res.pagination.next == 0.0_f64 {
                break;
            }
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "the API reports the next page number as a float"
            )]
            let next = res.pagination.next as i32;
            page = next;
        }
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ak_platform::generated::sys_directory::{
        GetRequest, Group, system_directory_server::SystemDirectory,
    };
    use authentik_client::{
        apis::configuration::Configuration,
        models::{self, PaginatedGroupList, Pagination, PartialUser},
    };
    use httptest::{Expectation, Server, matchers::*, responders::json_encoded};
    use tonic::Request;
    use uuid::Uuid;

    use crate::{components::directory::DirectoryComponent, context::testutils};

    #[tokio::test]
    async fn test_list_groups() {
        let dir = DirectoryComponent::new(testutils::test_context().await);
        dir.groups.write().await.push(Group {
            name: "test-group".to_string(),
            gid: 1000,
            members: vec![],
            passwd: "x".to_string(),
        });
        let res = dir
            .list_groups(Request::new(()))
            .await
            .unwrap()
            .into_inner()
            .groups;
        assert_eq!(res.len(), 1);
    }

    fn raw_group(name: &str, users: &[(i32, &str)], children: Vec<Uuid>) -> models::Group {
        models::Group::new(
            Uuid::new_v4(),
            1,
            name.to_owned(),
            None,
            Some(
                users
                    .iter()
                    .map(|(pk, n)| {
                        PartialUser::new(*pk, (*n).to_owned(), String::new(), String::new())
                    })
                    .collect(),
            ),
            vec![],
            None,
            children,
            None,
        )
    }

    #[tokio::test]
    async fn test_convert_group_includes_child_members() {
        let dir = DirectoryComponent::new(testutils::test_context().await);
        let grandchild = raw_group("grandchild", &[(3, "carol")], vec![]);
        let child = raw_group("child", &[(2, "bob"), (1, "alice")], vec![grandchild.pk]);
        let mut parent = raw_group("parent", &[(1, "alice")], vec![child.pk]);
        // Cycle back to the parent must not loop forever.
        let mut grandchild = grandchild;
        grandchild.children.push(parent.pk);
        parent.children.push(Uuid::new_v4());
        let all: HashMap<_, _> = [&parent, &child, &grandchild]
            .into_iter()
            .map(|g| (g.pk, g))
            .collect();

        let mut members = dir.convert_group(&parent, &all).members;
        members.sort();
        assert_eq!(members, vec!["alice", "bob", "carol"]);

        assert_eq!(dir.convert_group(&grandchild, &all).members.len(), 3);
        assert_eq!(dir.convert_group(&child, &all).members.len(), 3);
    }

    #[tokio::test]
    async fn test_fetch_all_groups_includes_users() {
        let server = Server::run();
        server.expect(
            Expectation::matching(all_of![
                request::method_path("GET", "/core/groups/"),
                request::query(url_decoded(contains(("include_users", "true")))),
                request::query(url_decoded(not(contains(key("is_superuser"))))),
            ])
            .respond_with(json_encoded(PaginatedGroupList::new(
                Pagination::new(0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0),
                vec![],
                Default::default(),
            ))),
        );
        let mut api = Configuration::new();
        api.base_path = server.url_str("/").trim_end_matches('/').to_string();

        let dir = DirectoryComponent::new(testutils::test_context().await);
        dir.fetch_all_groups(&api).await.unwrap();
    }

    #[tokio::test]
    async fn test_get_group() {
        let dir = DirectoryComponent::new(testutils::test_context().await);
        dir.groups.write().await.push(Group {
            name: "test-group".to_string(),
            gid: 1000,
            members: vec![],
            passwd: "x".to_string(),
        });

        let res = dir
            .get_group(Request::new(GetRequest {
                id: Some(1000),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(res.gid, 1000);

        let res = dir
            .get_group(Request::new(GetRequest {
                name: Some("test-group".to_string()),
                ..Default::default()
            }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(res.gid, 1000);

        assert!(
            dir.get_group(Request::new(GetRequest {
                name: Some("other-user".to_string()),
                ..Default::default()
            }))
            .await
            .is_err()
        );
    }
}
