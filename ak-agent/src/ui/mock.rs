//! Made-up authorizations for development builds, covering each state the list can show.

use ak_platform_authz::{AuthDetail, AuthOutcome, AuthRecord};
use ak_platform_authz_caller::{
    AiAgent, AiAgentEvidence, Caller, CallerApp, CallerProcess, CodeSignature,
};

fn proc(pid: u32, name: &str, cmdline: &str, signed: Option<bool>) -> CallerProcess {
    CallerProcess {
        pid,
        name: name.to_owned(),
        exe: cmdline.split(' ').next().map(Into::into),
        cmdline: cmdline.to_owned(),
        signature: signed.map(|valid| CodeSignature {
            valid,
            identifier: Some(format!("com.example.{name}")),
            team_id: Some("EXAMPLE123".to_owned()),
            signer: Some(format!("Developer ID Application: {name}")),
        }),
        user_id: Some("501".to_owned()),
        user: Some("jdoe".to_owned()),
    }
}

fn caller(chain: Vec<CallerProcess>) -> Caller {
    let app = chain.last().map(|a| CallerApp {
        pid: a.pid,
        name: a.name.clone(),
        path: a.exe.clone().unwrap_or_default(),
        bundle_id: Some(format!("com.example.{}", a.name)),
        icon: None,
    });
    Caller {
        chain,
        app,
        ..Default::default()
    }
}

fn record(minutes_ago: u64, caller: Option<Caller>) -> AuthRecord {
    let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default();
    AuthRecord {
        time: now.saturating_sub(minutes_ago * 60_000),
        action: "Token exchange",
        target: "grafana".to_owned(),
        pid: caller
            .as_ref()
            .and_then(|c| c.chain.first())
            .map_or(4242, |p| i64::from(p.pid)),
        cmdline: None,
        parent_cmdline: None,
        caller,
        outcome: AuthOutcome::Allowed,
        cached: false,
        details: Vec::new(),
        profile: Some("default".to_owned()),
    }
}

pub fn authorizations() -> Vec<AuthRecord> {
    let terminal = proc(
        10273,
        "iTerm2",
        "/Applications/iTerm.app/Contents/MacOS/iTerm2",
        Some(true),
    );
    let kubectl = proc(
        10403,
        "kubectl",
        "kubectl get pods -n monitoring",
        Some(true),
    );
    let claude = proc(
        24099,
        "claude",
        "/usr/local/bin/claude --resume",
        Some(true),
    );
    let ssh = proc(24120, "ssh", "ssh deploy@build-01.internal", Some(true));

    let mut cached = record(1, Some(caller(vec![kubectl.clone(), terminal.clone()])));
    "k8s-cluster-home".clone_into(&mut cached.target);
    cached.cached = true;

    let mut prompted = record(2, Some(caller(vec![kubectl, terminal.clone()])));
    "k8s-cluster-home".clone_into(&mut prompted.target);

    let mut agent = caller(vec![ssh, claude, terminal]);
    agent.ai_agent = Some(AiAgent {
        name: "Claude Code".to_owned(),
        pid: Some(24099),
        session: Some("6f1c2b9e".to_owned()),
        evidence: AiAgentEvidence::Env,
        vendor_signed: Some(true),
    });
    let mut ssh_login = record(9, Some(agent));
    ssh_login.action = "SSH";
    "build-01.internal".clone_into(&mut ssh_login.target);
    ssh_login.profile = Some("staging".to_owned());

    let mut denied = record(
        15,
        Some(caller(vec![proc(
            65200,
            "Code Helper",
            "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper",
            Some(true),
        )])),
    );
    denied.outcome = AuthOutcome::Denied;
    denied.cached = true;
    denied.profile = Some("staging".to_owned());
    "k8s-cluster-home".clone_into(&mut denied.target);

    let mut sudo = record(
        31,
        Some(caller(vec![proc(
            30110,
            "ak-sysd",
            "/usr/libexec/ak-sysd",
            Some(true),
        )])),
    );
    sudo.action = "Authorize";
    "sudo on web-03".clone_into(&mut sudo.target);
    sudo.profile = Some("work".to_owned());
    sudo.details = vec![
        AuthDetail {
            label: "Host".into(),
            value: "web-03.example.com".to_owned(),
        },
        AuthDetail {
            label: "Host user".into(),
            value: "jdoe".to_owned(),
        },
        AuthDetail {
            label: "Host command".into(),
            value: "systemctl restart nginx".to_owned(),
        },
    ];

    let mut unverified = caller(vec![proc(
        51002,
        "curl",
        "curl -H @- https://id.example.com/api/v3/core/users/me/",
        None,
    )]);
    unverified.unverified = Some("the process's executable changed after it started".to_owned());
    let mut token = record(47, Some(unverified));
    token.outcome = AuthOutcome::Denied;
    token.action = "Current token";
    "authentik".clone_into(&mut token.target);

    let mut detached = caller(vec![proc(52010, "python3", "python3 sync.py", Some(false))]);
    detached.detached = true;
    let mut failed = record(63, Some(detached));
    failed.outcome = AuthOutcome::Failed;
    failed.action = "Who am I";
    "authentik".clone_into(&mut failed.target);
    failed.profile = Some("work".to_owned());

    let mut unknown = record(120, None);
    unknown.profile = None;

    vec![
        cached, prompted, ssh_login, denied, sudo, token, failed, unknown,
    ]
}
