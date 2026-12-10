use std::io;

use clap::CommandFactory as _;
use clap_complete::{Shell, generate};
use eyre::Result;

use crate::SysdArgs;

pub fn completions(shell: Shell) -> Result<()> {
    generate(
        shell,
        &mut SysdArgs::command(),
        "ak-sysd",
        &mut io::stdout(),
    );
    Ok(())
}
