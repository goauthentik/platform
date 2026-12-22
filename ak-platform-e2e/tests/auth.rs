use ak_platform_e2e::{
    CmdTestCase, TestMachine, agent_setup, assert_no_apparmor_denials, cleanup_hosts, cmd_test,
    join_domain, must_exec, test_init,
};

#[tokio::test(flavor = "multi_thread")]
async fn test_auth_identity_agent() {
    test_init();
    let tm = TestMachine::new().await.expect("test machine");
    join_domain(&tm).await.expect("join domain");
    agent_setup(&tm).await.expect("agent setup");
    // The first login has to create the home directory.
    must_exec(&tm, "test ! -e /home/akadmin", &[])
        .await
        .expect("no home yet");

    let ssh_opts = "-o StrictHostKeyChecking=no -o \
                    IdentityAgent=~/.local/share/authentik/agent-ssh.sock -o ForwardAgent=yes";

    cmd_test(
        &tm,
        vec![
            CmdTestCase {
                name: "ssh_env".to_string(),
                cmd: format!("ssh {} akadmin@$(hostname) env", ssh_opts),
                expects: vec!["SSH_CONNECTION".to_string()],
            },
            CmdTestCase {
                name: "ssh_home_created".to_string(),
                cmd: format!(
                    "ssh {} akadmin@$(hostname) 'pwd; stat -c %U:%a ~'",
                    ssh_opts
                ),
                expects: vec!["/home/akadmin".to_string(), "akadmin:700".to_string()],
            },
            CmdTestCase {
                name: "ssh_ak_whoami".to_string(),
                cmd: format!("ssh {} akadmin@$(hostname) ak whoami", ssh_opts),
                expects: vec!["akadmin".to_string()],
            },
        ],
    )
    .await
    .expect("cmd test");

    assert_no_apparmor_denials(&tm.container)
        .await
        .expect("no apparmor denials");

    cleanup_hosts().await.expect("cleanup");
}

/// sudo over SSH is approved through the forwarded agent. Without NOPASSWD, so PAM
/// actually runs: classic sudo (24.04) resets its environment first, which hides the
/// session id and SSH_AUTH_SOCK from ak-pam, sudo-rs (26.04) doesn't.
#[tokio::test(flavor = "multi_thread")]
async fn test_auth_sudo_over_ssh() {
    test_init();
    let tm = TestMachine::new().await.expect("test machine");
    join_domain(&tm).await.expect("join domain");
    agent_setup(&tm).await.expect("agent setup");
    // OpenSSH >= 10.1 puts forwarded agent sockets in ~/.ssh/agent, so without a home
    // there is no SSH_AUTH_SOCK.
    must_exec(
        &tm,
        "echo 'akadmin ALL=(ALL) ALL' > /etc/sudoers.d/akadmin && chmod 0440 \
         /etc/sudoers.d/akadmin && install -d -m 700 -o akadmin -g akadmin /home/akadmin",
        &[],
    )
    .await
    .expect("sudoers");

    let ssh_opts = "-o StrictHostKeyChecking=no -o \
                    IdentityAgent=~/.local/share/authentik/agent-ssh.sock -o ForwardAgent=yes";

    cmd_test(
        &tm,
        vec![CmdTestCase {
            // -S with no input: a password prompt fails instead of hanging.
            name: "ssh_sudo".to_string(),
            cmd: format!(
                "ssh {} akadmin@$(hostname) 'sudo -S whoami </dev/null'",
                ssh_opts
            ),
            expects: vec!["root".to_string()],
        }],
    )
    .await
    .expect("cmd test");

    assert_no_apparmor_denials(&tm.container)
        .await
        .expect("no apparmor denials");

    cleanup_hosts().await.expect("cleanup");
}

/// Verifies that a user unknown to authentik is PAM_IGNOREd by the authentik
/// module, allowing the rest of the PAM stack to handle authentication so the
/// user can still log in via local credentials.
#[tokio::test(flavor = "multi_thread")]
async fn test_auth_local_only_user() {
    test_init();
    let tm = TestMachine::new().await.expect("test machine");
    join_domain(&tm).await.expect("join domain");

    // Create a local user that is not registered in authentik
    must_exec(&tm, "useradd -m localonly", &[])
        .await
        .expect("useradd");
    must_exec(
        &tm,
        "ssh-keygen -t ed25519 -f /tmp/localonly_key -N '' -q",
        &[],
    )
    .await
    .expect("ssh-keygen");
    must_exec(
        &tm,
        "install -d -m 700 -o localonly -g localonly /home/localonly/.ssh",
        &[],
    )
    .await
    .expect("install .ssh");
    must_exec(
        &tm,
        "cp /tmp/localonly_key.pub /home/localonly/.ssh/authorized_keys",
        &[],
    )
    .await
    .expect("copy pubkey");
    must_exec(
        &tm,
        "chown localonly: /home/localonly/.ssh/authorized_keys && chmod 600 \
         /home/localonly/.ssh/authorized_keys",
        &[],
    )
    .await
    .expect("chown/chmod");

    let ssh_opts = "-i /tmp/localonly_key -o StrictHostKeyChecking=no -o BatchMode=yes";

    cmd_test(
        &tm,
        vec![
            CmdTestCase {
                // The authentik PAM module returns PAM_IGNORE for this user;
                // pam_unix handles auth and login succeeds.
                name: "local_only_user_can_ssh".to_string(),
                cmd: format!("ssh {} localonly@localhost whoami", ssh_opts),
                expects: vec!["localonly".to_string()],
            },
            CmdTestCase {
                // Sanity-check: the local user is NOT visible through the authentik
                // NSS module (only through the system databases).
                name: "local_only_user_not_in_authentik_directory".to_string(),
                cmd: "getent passwd localonly".to_string(),
                expects: vec!["localonly".to_string(), "/home/localonly".to_string()],
            },
        ],
    )
    .await
    .expect("cmd test");

    assert_no_apparmor_denials(&tm.container)
        .await
        .expect("no apparmor denials");

    cleanup_hosts().await.expect("cleanup");
}
