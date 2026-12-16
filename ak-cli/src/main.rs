use std::process::ExitCode;

use ak_platform::{
    client::user::{AnyService, Client},
    grpc::assert_response_valid,
    log::{LevelFilter, LogBuilder, set_log_level},
    paths::DEFAULT_PROFILE,
    string::PlatformString,
};
use clap::{Parser, Subcommand};
use clap_complete::Shell;
use eyre::{Result, WrapErr as _};

use crate::commands::{auth::AuthCommands, config::ConfigCommands};

pub mod api;
pub mod auth;
pub mod cache;
pub mod commands;
pub mod format;
pub mod mcp;

#[derive(Parser, Clone)]
#[command(name = "authentik CLI")]
#[command(about, long_about = None)]
pub struct CliArgs {
    /// Enable debug logging
    #[arg(short, long, default_value_t = false, global = true)]
    verbose: bool,
    /// Output JSON data
    #[arg(short, long, default_value_t = false, global = true)]
    json: bool,
    /// A name for the profile
    #[arg(short, long, global = true)]
    profile: Option<String>,
    /// Socket the agent is listening on
    #[arg(short, long, global = true)]
    socket: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Clone)]
enum Commands {
    /// Check user account details for a given profile
    Whoami,
    /// Version of authentik Agent components
    Version,
    /// Status of all profiles; fails if any needs attention
    Status,
    /// Switch to a different active profile
    #[command(alias = "s")]
    SwitchProfile { profile: Option<String> },

    /// Configure authentik CLI
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },
    /// Commands for authenticating with different CLI applications.
    Auth {
        #[command(subcommand)]
        command: AuthCommands,
    },
    /// Generate shell completion scripts
    Completion {
        /// Shell to generate completions for
        shell: Shell,
    },
    /// Directly interact with the authentik API
    Api(api::ApiArgs),
    /// Run an MCP (Model Context Protocol) server over stdio
    Mcp {
        /// Expose the `api_call_dangerous` tool, which calls the authentik API as the current user
        /// instead of as an agent identity
        #[arg(long)]
        allow_dangerous_api: bool,
    },
}

#[derive(Clone)]
pub struct App {
    args: CliArgs,
    client: Option<Client<AnyService>>,
    active_profile: Option<String>,
}

impl App {
    pub fn new(args: CliArgs) -> Self {
        Self {
            args,
            client: None,
            active_profile: None,
        }
    }

    pub async fn profile(&mut self) -> String {
        if let Some(p) = self.active_profile.as_ref() {
            p.clone()
        } else {
            let p = self.lookup_profile().await;
            self.active_profile = Some(p.clone());
            p
        }
    }

    async fn lookup_profile(&self) -> String {
        if let Some(p) = &self.args.profile {
            tracing::debug!(profile = p, "Using argument-specified profile");
            return p.clone();
        }
        let cp: Result<String> = async {
            let res = self
                .clone()
                .user()
                .await?
                .ctrl()
                .current_profile(())
                .await?
                .into_inner();
            assert_response_valid(res.header)?;
            Ok(res.profile)
        }
        .await;
        match cp {
            Ok(p) => {
                tracing::debug!(profile = p, "Using currently selected profile");
                p
            }
            Err(e) => {
                tracing::warn!("failed to get profile from agent: {e:?}");
                DEFAULT_PROFILE.to_owned()
            }
        }
    }

    pub async fn user(self) -> Result<Client<AnyService>> {
        match self.client {
            Some(c) => Ok(c),
            None => Ok(Client::new(self.args.socket)
                .await
                .wrap_err("failed to connect to user agent")?),
        }
    }
}

#[ak_meta::main("ak-cli")]
async fn main() -> ExitCode {
    ak_platform::restore_sigpipe();
    let cli = CliArgs::parse();

    let default_level = if cli.verbose {
        LevelFilter::Trace
    } else {
        LevelFilter::Warn
    };
    LogBuilder::new(PlatformString::new().with_darwin("ak-cli"))
        .allow_platform(true)
        .with_default_filters()
        .default_level(default_level)
        .enable();

    let app = App::new(cli.clone());

    let res = match &cli.command {
        Commands::Completion { shell } => commands::completions::completions(*shell),
        Commands::Whoami => commands::whoami::whoami(app).await,
        Commands::Version => commands::version::version(app).await,
        Commands::Status => commands::config::list_profiles(app, true).await,
        Commands::SwitchProfile { profile } => commands::config::switch_profile(app, profile).await,
        Commands::Config { command } => match command {
            ConfigCommands::ListProfiles => commands::config::list_profiles(app, false).await,
            ConfigCommands::DeleteProfile { profile } => {
                commands::config::delete_profile(app, profile).await
            }
            ConfigCommands::Setup {
                authentik_url,
                client_id,
                app_slug,
            } => commands::config::setup(app, authentik_url, client_id, app_slug).await,
        },
        Commands::Auth { command } => {
            // If not in verbose, set a higher default log level as the output matters
            if !cli.verbose {
                set_log_level(LevelFilter::Error);
            }
            commands::auth::handle(command.clone(), app).await
        }
        Commands::Api(args) => api::exec_api_command(app, args).await,
        Commands::Mcp {
            allow_dangerous_api,
        } => commands::mcp::mcp(app, *allow_dangerous_api).await,
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error running command: {e:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::auth::AuthCommands;

    fn vault_args(argv: &[&str]) -> Option<Vec<String>> {
        let base = [
            "ak", "auth", "vault", "-c", "id", "-r", "role", "-a", "http://x", "--",
        ];
        let cli = CliArgs::try_parse_from(base.iter().chain(argv)).ok()?;
        match cli.command {
            Commands::Auth {
                command: AuthCommands::Vault { args, .. },
            } => Some(args),
            _ => None,
        }
    }

    #[test]
    fn vault_alias_passes_args_through() {
        for argv in [
            &["kv", "get", "-format=json", "-field", "x", "secret/foo"][..],
            &["--help"],
            &["-version"],
            &["-h"],
            &["read", "-p", "-v", "-s"],
            &[],
        ] {
            assert_eq!(
                vault_args(argv),
                Some(argv.iter().map(|a| a.to_string()).collect()),
                "{argv:?}"
            );
        }
    }
}
