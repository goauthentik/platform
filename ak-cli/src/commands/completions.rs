use std::io;

use clap::CommandFactory as _;
use clap_complete::{Shell, generate};
use eyre::Result;

use crate::CliArgs;

pub fn completions(shell: Shell) -> Result<()> {
    generate(shell, &mut CliArgs::command(), "ak", &mut io::stdout());
    Ok(())
}
