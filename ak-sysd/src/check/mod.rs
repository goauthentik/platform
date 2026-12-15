use std::collections::{BTreeMap, HashMap};

use ak_platform::{
    client::sysd::Client,
    generated::{
        ping::ping_client::PingClient, sys_ctrl::Domain,
        sys_directory::system_directory_client::SystemDirectoryClient,
    },
    http::client_builder,
    paths::{SysdSocketID, sysd_socket_path},
};
use chrono::{DateTime, Utc};
use eyre::{Result, bail, eyre};
use serde::Serialize;

/// Tokens are signed and checked against the local clock, so more drift than this breaks
/// authentication.
const MAX_CLOCK_SKEW_SECS: i64 = 60;

#[derive(Serialize)]
pub struct CheckResult {
    pub category: String,
    pub message: String,
    pub success: bool,
}

fn result_from_error(category: &str, message: impl std::fmt::Display) -> CheckResult {
    CheckResult {
        category: category.to_owned(),
        message: message.to_string(),
        success: false,
    }
}

/// Runs setup diagnostics and prints a pass/fail tree, mirroring Go's
/// `ak-sysd troubleshoot check` subcommand output
/// (`pkg/agent_system/check/{check.go,check_nss.go,check_pam.go}`).
#[expect(clippy::print_stdout, reason = "CLI output")]
pub async fn run_checks(json: bool) -> Result<()> {
    let mut results = vec![check_agent_connectivity().await];
    // NSS and PAM only exist on Linux.
    if cfg!(target_os = "linux") {
        results.extend([
            check_nss_passwd(),
            check_nss_shadow(),
            check_nss_group(),
            check_pam_auth(),
            check_pam_session(),
        ]);
        results.push(check_nss_direct().await);
    }
    results.extend(check_domains().await);

    let all_ok = results.iter().all(|r| r.success);
    if json {
        println!("{}", serde_json::to_string(&results)?);
    } else {
        let mut by_category: BTreeMap<String, Vec<CheckResult>> = BTreeMap::new();
        for r in results {
            by_category.entry(r.category.clone()).or_default().push(r);
        }
        for (cat, results) in &by_category {
            println!("{cat}");
            for r in results {
                let mark = if r.success { "[OK]" } else { "[FAIL]" };
                println!("  {mark} {}", r.message);
            }
        }
    }

    if !all_ok {
        bail!("one or more checks failed");
    }
    Ok(())
}

/// Parses `/etc/nsswitch.conf` into a map of database name -> configured
/// sources, mirroring Go's `_readNSSWitch` (`check/utils.go`).
fn read_nsswitch() -> Result<HashMap<String, String>> {
    let raw = std::fs::read_to_string("/etc/nsswitch.conf")?;
    let mut dbs = HashMap::new();
    for line in raw.split('\n') {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let Some((db, sources)) = line.split_once(':') else {
            continue;
        };
        dbs.insert(db.trim().to_owned(), sources.trim().to_owned());
    }
    Ok(dbs)
}

/// Reads `/etc/pam.d/<name>`, mirroring Go's `_readPAMConfig` (`check/utils.go`).
fn read_pam_config(name: &str) -> Result<String> {
    Ok(std::fs::read_to_string(
        std::path::Path::new("/etc/pam.d").join(name),
    )?)
}

fn check_nss_passwd() -> CheckResult {
    match read_nsswitch() {
        Ok(nss) => {
            if nss.get("passwd").is_some_and(|v| v.contains("authentik")) {
                CheckResult {
                    category: "NSS".to_owned(),
                    message: "nsswitch uses authentik for passwd lookups".to_owned(),
                    success: true,
                }
            } else {
                result_from_error("NSS", "nsswitch passwd not configured to use authentik")
            }
        }
        Err(e) => result_from_error("NSS", e),
    }
}

fn check_nss_shadow() -> CheckResult {
    match read_nsswitch() {
        Ok(nss) => {
            if nss.get("shadow").is_some_and(|v| v.contains("authentik")) {
                CheckResult {
                    category: "NSS".to_owned(),
                    message: "nsswitch uses authentik for shadow lookups".to_owned(),
                    success: true,
                }
            } else {
                result_from_error("NSS", "nsswitch shadow not configured to use authentik")
            }
        }
        Err(e) => result_from_error("NSS", e),
    }
}

fn check_nss_group() -> CheckResult {
    match read_nsswitch() {
        Ok(nss) => {
            if nss.get("group").is_some_and(|v| v.contains("authentik")) {
                CheckResult {
                    category: "NSS".to_owned(),
                    message: "nsswitch uses authentik for group lookups".to_owned(),
                    success: true,
                }
            } else {
                result_from_error("NSS", "nsswitch group not configured to use authentik")
            }
        }
        Err(e) => result_from_error("NSS", e),
    }
}

fn check_pam_auth() -> CheckResult {
    match read_pam_config("common-auth") {
        Ok(cfg) => {
            if cfg.contains("pam_authentik.so") {
                CheckResult {
                    category: "PAM".to_owned(),
                    message: "PAM uses authentik for authentication".to_owned(),
                    success: true,
                }
            } else {
                result_from_error("PAM", "PAM authentication not configured to use authentik")
            }
        }
        Err(e) => result_from_error("PAM", e),
    }
}

fn check_pam_session() -> CheckResult {
    match read_pam_config("common-session") {
        Ok(cfg) => {
            if cfg.contains("pam_authentik.so") {
                CheckResult {
                    category: "PAM".to_owned(),
                    message: "PAM uses authentik for sessions".to_owned(),
                    success: true,
                }
            } else {
                result_from_error("PAM", "PAM sessions not configured to use authentik")
            }
        }
        Err(e) => result_from_error("PAM", e),
    }
}

async fn check_nss_direct() -> CheckResult {
    let path = sysd_socket_path(SysdSocketID::Default).for_current();
    let attempt = async {
        let channel = ak_platform::grpc::grpc_endpoint(path).await?;
        let mut client = SystemDirectoryClient::new(channel);
        let users = client.list_users(()).await?.into_inner();
        Ok::<usize, eyre::Report>(users.users.len())
    };

    match attempt.await {
        Ok(count) => CheckResult {
            category: "NSS".to_owned(),
            message: format!("Successfully listed {count} authentik users"),
            success: true,
        },
        Err(e) => result_from_error("NSS", e),
    }
}

async fn check_agent_connectivity() -> CheckResult {
    let path = sysd_socket_path(SysdSocketID::Default).for_current();
    let attempt = async {
        let channel = ak_platform::grpc::grpc_endpoint(path).await?;
        let mut client = PingClient::new(channel);
        client.ping(()).await?;
        Ok::<(), eyre::Report>(())
    };

    match attempt.await {
        Ok(()) => CheckResult {
            category: "Agent".to_owned(),
            message: "sysd is reachable on the default socket".to_owned(),
            success: true,
        },
        Err(e) => CheckResult {
            category: "Agent".to_owned(),
            message: format!("sysd is not reachable: {e}"),
            success: false,
        },
    }
}

/// Per-domain health, plus reachability, TLS and clock skew against each domain's authentik.
async fn check_domains() -> Vec<CheckResult> {
    let list = async {
        let client = Client::new(SysdSocketID::CTRL).await?;
        Ok::<_, eyre::Report>(client.ctrl().domain_list(()).await?.into_inner())
    };
    let list = match list.await {
        Ok(list) => list,
        Err(e) => {
            return vec![result_from_error(
                "Domains",
                format!("failed to list domains (needs root): {e}"),
            )];
        }
    };
    if list.domains.is_empty() {
        return vec![result_from_error("Domains", "no domain joined")];
    }

    let mut results = vec![match &list.active {
        Some(d) => CheckResult {
            category: "Domains".to_owned(),
            message: format!("active domain is '{}'", d.name),
            success: true,
        },
        None => result_from_error(
            "Domains",
            "no usable domain: every domain is disabled or has no token, rejoin it",
        ),
    }];
    for d in &list.domains {
        results.push(check_domain_health(d));
        results.push(check_domain_clock(d).await);
    }
    results
}

fn check_domain_health(d: &Domain) -> CheckResult {
    if d.healthy == Some(true) {
        CheckResult {
            category: "Domains".to_owned(),
            message: format!("'{}': sysd can reach authentik with its token", d.name),
            success: true,
        }
    } else {
        result_from_error(
            "Domains",
            format!(
                "'{}': sysd's last check against authentik failed, see the sysd logs",
                d.name
            ),
        )
    }
}

async fn check_domain_clock(d: &Domain) -> CheckResult {
    let attempt = async {
        let res = client_builder()
            .build()?
            .get(format!("{}/-/health/live/", d.url.trim_end_matches('/')))
            .send()
            .await?;
        let date = res
            .headers()
            .get(reqwest::header::DATE)
            .ok_or_else(|| eyre!("response has no Date header"))?
            .to_str()?;
        let server = DateTime::parse_from_rfc2822(date)?;
        Ok::<i64, eyre::Report>(clock_skew_secs(server.with_timezone(&Utc), Utc::now()))
    };
    match attempt.await {
        Ok(skew) if skew.abs() <= MAX_CLOCK_SKEW_SECS => CheckResult {
            category: "Domains".to_owned(),
            message: format!("'{}': reachable, clock skew {skew}s", d.name),
            success: true,
        },
        Ok(skew) => result_from_error(
            "Domains",
            format!(
                "'{}': clock is {skew}s off from authentik, more than {MAX_CLOCK_SKEW_SECS}s",
                d.name
            ),
        ),
        // `{:#}` keeps the cause chain, which is where TLS errors are.
        Err(e) => result_from_error(
            "Domains",
            format!("'{}': {} unreachable: {e:#}", d.name, d.url),
        ),
    }
}

/// Seconds the local clock is ahead of the server's; the `Date` header only has whole seconds.
fn clock_skew_secs(server: DateTime<Utc>, local: DateTime<Utc>) -> i64 {
    local.signed_duration_since(server).num_seconds()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skew_from_date_header() {
        let server = DateTime::parse_from_rfc2822("Tue, 15 Dec 2026 10:00:00 GMT")
            .expect("failed to parse date")
            .with_timezone(&Utc);
        let local = server + chrono::TimeDelta::seconds(90);
        assert_eq!(clock_skew_secs(server, local), 90);
        assert_eq!(clock_skew_secs(local, server), -90);
    }
}
