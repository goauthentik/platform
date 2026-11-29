//! VM-based e2e harness (Incus), so Unix-only.
#![cfg(unix)]

use std::{env, path::PathBuf, time::Duration};

use ak_flow_executor::executor::FlowExecutor;
use ak_platform::http::ReqwestResponseError;
use ak_platform::log::{LevelFilter, LogBuilder};
use ak_platform::oauth::device_flow::{poll_for_device_token, request_device_authorization};
use ak_platform::string::PlatformString;
use authentik_client::apis::{configuration::Configuration as AkConfig, endpoints_api};
use eyre::{Context, ContextCompat, Result, bail};
use url::Url;

pub mod test_machine;
pub mod vm;
pub use test_machine::TestMachine;

pub fn test_init() {
    LogBuilder::new(PlatformString::new())
        .force_stdout(true)
        .default_level(LevelFilter::Trace)
        .with_default_filters()
        .enable();
}

pub fn is_ci() -> bool {
    env::var("CI").as_deref() == Ok("true")
}

pub fn local_authentik_url() -> String {
    if is_ci() {
        env::var("AK_URL").unwrap_or_else(|_| "http://localhost:9000".to_string())
    } else {
        "http://host.docker.internal:9123".to_string()
    }
}

pub fn authentik_creds() -> (String, String) {
    if is_ci() {
        (
            "akadmin".to_string(),
            env::var("AK_PASSWORD").unwrap_or_default(),
        )
    } else {
        (
            "akadmin".to_string(),
            "this-password-is-for-testing-dont-use".to_string(),
        )
    }
}

pub fn authentik_token() -> String {
    if is_ci() {
        env::var("AK_TOKEN").unwrap_or_default()
    } else {
        "this-token-is-for-testing-dont-use".to_string()
    }
}

/// Returns a host-local path for a repo-relative directory, respecting LOCAL_WORKSPACE.
pub fn lookup_repo_dir(rel: &str) -> PathBuf {
    let rel_clean = rel.trim_start_matches('/');
    if let Ok(lw) = env::var("LOCAL_WORKSPACE") {
        return PathBuf::from(lw).join(rel_clean);
    }
    // CARGO_MANIFEST_DIR points to ak-platform-e2e/ at compile time; its parent
    // is the workspace root regardless of where cargo-nextest sets the runtime CWD.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().unwrap_or(&manifest);
    root.join(rel_clean)
}

/// The single `<ext>` package (`deb`/`rpm`) in `bin/<dir>/`.
pub fn package_file(dir: &str, ext: &str) -> Result<PathBuf> {
    let path = lookup_repo_dir(&format!("bin/{dir}"));
    for entry in std::fs::read_dir(&path).wrap_err(format!("reading {}", path.display()))? {
        let p = entry?.path();
        if p.extension().is_some_and(|e| e == ext) {
            return Ok(p);
        }
    }
    bail!("no .{ext} in {}", path.display())
}

/// Creates a reqwest::Client with an active authentik session cookie by
/// executing the default-authentication-flow step-by-step.
pub async fn authenticated_session() -> Result<reqwest::Client> {
    let base_url = local_authentik_url();
    let (username, password) = authentik_creds();

    let mut fe = FlowExecutor::builder()
        .base_url(format!("{}/api/v3", base_url))
        .flow("default-authentication-flow")
        .with_answer("ak-stage-identification", &username)
        .set_secrets(password, false)
        .build()
        .await?;
    fe.execute().await?;

    Ok(fe.get_client())
}

/// Sets up the ak CLI agent in the test machine.
///
/// Uses the OAuth device flow with the authenticated session auto-approving the
/// consent, then sets AK_CLI_ACCESS_TOKEN / AK_CLI_REFRESH_TOKEN and runs
/// `ak config setup` in the test machine.
pub async fn agent_setup(tm: &TestMachine) -> Result<()> {
    tracing::info!("Setting up agent");
    let base_url = local_authentik_url();
    let mut base = Url::parse(&base_url).wrap_err("invalid authentik URL")?;
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }

    let device_code_url = base
        .join("application/o/device/")
        .wrap_err("invalid device URL")?;
    let token_url = base
        .join("application/o/token/")
        .wrap_err("invalid token URL")?;
    let scopes = [
        "openid",
        "profile",
        "email",
        "offline_access",
        "goauthentik.io/api",
    ];

    let auth = request_device_authorization(
        &device_code_url,
        "authentik-cli",
        &scopes,
        None,
        "ak-platform-e2e",
    )
    .await
    .wrap_err("device flow initialization failed")?;
    let verification_uri = auth
        .verification_uri_complete
        .clone()
        .unwrap_or_else(|| auth.verification_uri.clone());

    // Auto-approve: visit the verification URI (pre-filled with the user code
    // when the server provides one) with an authenticated session, then submit
    // the implicit consent form.
    let auth_client = authenticated_session().await?;
    auth_client
        .get(verification_uri.as_str())
        .send()
        .await
        .wrap_err("failed to visit verification URI")?;

    let consent_url = format!(
        "{}/api/v3/flows/executor/default-provider-authorization-implicit-consent/?format=json",
        base_url
    );
    if let Ok(resp) = auth_client.get(&consent_url).send().await
        && let Ok(challenge) = resp.json::<serde_json::Value>().await
    {
        let component = challenge["component"].as_str().unwrap_or("").to_string();
        let _ = auth_client
            .post(&consent_url)
            .json(&serde_json::json!({ "component": component }))
            .send()
            .await;
    }

    let token_response =
        poll_for_device_token(&token_url, "authentik-cli", &auth, None, "ak-platform-e2e")
            .await
            .wrap_err("device flow polling failed")?;

    let ak_url = &tm.authentik_url;
    let access_token = token_response.access_token;
    let refresh_token = token_response.refresh_token.unwrap_or_default();
    must_exec(
        tm,
        &format!("ak config setup -a {}", ak_url),
        &[
            ("AK_CLI_ACCESS_TOKEN", &access_token),
            ("AK_CLI_REFRESH_TOKEN", &refresh_token),
        ],
    )
    .await?;

    Ok(())
}

/// Enrolls the test machine in the authentik domain and waits for the akadmin user
/// to appear in the NSS database.
///
/// Call `cleanup_hosts().await` in your test's cleanup to remove the enrolled device.
pub async fn join_domain(tm: &TestMachine) -> Result<()> {
    tracing::info!("Joining domain...");
    let ak_url = &tm.authentik_url;
    must_exec(
        tm,
        &format!("ak-sysd domains join ak -a {}", ak_url),
        &[("AK_SYS_INSECURE_ENV_TOKEN", "test-enroll-key")],
    )
    .await
    .wrap_err("ak-sysd domains join failed")?;

    // Retry until akadmin appears in the NSS database (NSS module may take a moment)
    for attempt in 0..20 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let (rc1, out1) = exec_command(tm, "getent passwd", &[]).await?;
        if rc1 == 0 && out1.contains("akadmin") {
            let (rc2, out2) = exec_command(tm, "getent passwd akadmin", &[]).await?;
            if rc2 == 0 && out2.contains("akadmin") {
                return Ok(());
            }
        }
    }

    bail!("akadmin not found in passwd after 20 attempts (~40 s)")
}

/// Removes all enrolled devices from authentik via the admin API.
pub async fn cleanup_hosts() -> Result<()> {
    let base_url = local_authentik_url();
    let token = authentik_token();

    // Use raw reqwest to avoid generated-client serde failures on nullable UUID fields.
    let body: serde_json::Value = reqwest::Client::new()
        .get(format!("{}/api/v3/endpoints/devices/", base_url))
        .query(&[("page_size", "100")])
        .bearer_auth(&token)
        .send()
        .await
        .wrap_err("failed to list devices")?
        .error_with_response()
        .await
        .wrap_err("failed to list devices")?
        .json()
        .await
        .wrap_err("failed to parse device list")?;

    let results = body["results"]
        .as_array()
        .wrap_err("invalid device list response")?;
    let count = results.len();

    let mut config = AkConfig::new();
    config.base_path = format!("{}/api/v3", base_url);
    config.bearer_access_token = Some(token);

    for device in results {
        if let Some(uuid) = device["device_uuid"].as_str() {
            endpoints_api::endpoints_devices_destroy(&config, uuid)
                .await
                .wrap_err("failed to destroy device")?;
        }
    }
    tracing::info!("Deleted {} devices", count);

    Ok(())
}

/// Executes a shell command in the test machine, returning (exit_code, output).
pub async fn exec_command(
    tm: &TestMachine,
    cmd: &str,
    env_vars: &[(&str, &str)],
) -> Result<(i64, String)> {
    if !is_ci() {
        tracing::info!("[exec] {}", cmd);
    }
    // Every exec reports coverage, including the PAM/NSS modules it loads.
    let profile = format!("{}/default_%m_%p.profraw", test_machine::PROFILE_DIR);
    let mut env_vars = env_vars.to_vec();
    env_vars.push(("LLVM_PROFILE_FILE", &profile));
    let (exit_code, stdout_str, stderr_str) = tm
        .vm
        .exec(cmd, &env_vars)
        .await
        .wrap_err(format!("exec failed: '{}'", cmd))?;

    if is_ci() {
        eprintln!("::group::{cmd} (Exit code {exit_code})");
    } else {
        tracing::info!("[exec] {} exit={}", cmd, exit_code);
    }
    stdout_str
        .lines()
        .for_each(|l| tracing::info!("[stdout] {}", l));
    stderr_str
        .lines()
        .for_each(|l| tracing::warn!("[stderr] {}", l));

    if is_ci() {
        eprintln!("::endgroup::");
    }
    let output = format!("{}{}", stdout_str, stderr_str);

    Ok((exit_code, output))
}

/// Executes a shell command in the test machine, returning its output or an error on
/// non-zero exit code.
pub async fn must_exec(tm: &TestMachine, cmd: &str, env_vars: &[(&str, &str)]) -> Result<String> {
    let (exit_code, output) = exec_command(tm, cmd, env_vars).await?;
    if exit_code != 0 {
        bail!(
            "command '{}' exited with code {}: {}",
            cmd,
            exit_code,
            output
        );
    }
    Ok(output)
}

/// Fails if the kernel logged an AppArmor denial for an authentik path
pub async fn assert_no_apparmor_denials(tm: &TestMachine) -> Result<()> {
    // Scoped to authentik paths so unrelated host denials don't fail the test.
    let (exit_code, output) = exec_command(
        tm,
        r#"journalctl --no-pager | grep 'apparmor="DENIED"' \
            | grep -E 'name="(/att/[^"]*)?/(etc|run)/authentik/'"#,
        &[],
    )
    .await?;
    if exit_code == 0 {
        bail!("AppArmor denied access to authentik paths:\n{}", output);
    }
    Ok(())
}

/// A single parameterized command test case.
pub struct CmdTestCase {
    pub name: String,
    pub cmd: String,
    pub expects: Vec<String>,
}

/// Runs a series of command test cases against the test machine, asserting that each
/// expected string is present in the command's output.
pub async fn cmd_test(tm: &TestMachine, cases: Vec<CmdTestCase>) -> Result<()> {
    for case in cases {
        let output = must_exec(tm, &case.cmd, &[]).await?;
        for expected in &case.expects {
            assert!(
                output.contains(expected.as_str()),
                "test '{}' (cmd: {}): expected {:?} in output {:?}",
                case.name,
                case.cmd,
                expected,
                output,
            );
        }
    }
    Ok(())
}
