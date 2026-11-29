//! Builds the base VM image ahead of the e2e tests (`make test-e2e-image`),
//! then boots one VM from it as a smoke check and prints where its boot time
//! goes. Without it, the first `TestMachine::new()` builds the image.

#[cfg(unix)]
#[tokio::main(flavor = "multi_thread")]
async fn main() -> eyre::Result<()> {
    use ak_platform_e2e::{TestMachine, exec_command, test_init, test_machine::base_image};

    test_init();
    println!("{}", base_image().await?);
    let tm = TestMachine::new().await?;
    exec_command(
        &tm,
        "systemd-analyze; systemd-analyze critical-chain; systemd-analyze blame | head -25",
        &[],
    )
    .await?;
    Ok(())
}

#[cfg(not(unix))]
fn main() {}
