mod adapter;
mod api;
mod archive;
mod attention;
mod daemon;
mod event;
mod ingest;
mod install;
mod layout;
mod paths;
mod redact;
mod risk;
mod shell;
mod shim;
mod store;
mod trash;
mod views;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "An attention queue for coding agents")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Record events and serve the UI
    Daemon {
        #[arg(long, default_value_t = 4777)]
        port: u16,
    },
    /// Forward one hook payload from stdin (used by the harness, not by you)
    Hook { harness: String },
    /// Add Switchboard's hooks to your agents, after showing the changes
    Install {
        /// Do not ask before writing
        #[arg(long)]
        yes: bool,
    },
    /// Remove the hooks and restore your original settings
    Uninstall {
        #[arg(long)]
        yes: bool,
    },
    /// Print the UI address
    Url,
}

fn main() -> Result<()> {
    // Handled before anything that could fail or print: a hook must never disturb the agent.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("hook") {
        std::panic::set_hook(Box::new(|_| {}));
        let harness = args.next().unwrap_or_default();
        let _ = std::panic::catch_unwind(|| shim::run(&harness));
        return Ok(());
    }
    let paths = paths::Paths::find().context("HOME is not set")?;
    match Cli::parse().command {
        Command::Daemon { port } => daemon::run(&paths, port),
        Command::Hook { .. } => unreachable!("handled above"),
        Command::Install { yes } => install::install(&paths, yes),
        Command::Uninstall { yes } => install::uninstall(&paths, yes),
        Command::Url => {
            println!("{}", paths.url()?);
            Ok(())
        }
    }
}
