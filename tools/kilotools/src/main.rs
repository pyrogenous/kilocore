//! kilocore developer tools. Without arguments the window opens; every job is also a
//! subcommand for terminals and scripts.

mod bench;
mod builder;
mod datagen;
mod gui;
mod icon;
mod sys;
mod task;

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use task::Ctx;

#[derive(Parser)]
#[command(
    name = "kilotools",
    about = "kilocore developer tools (no arguments: open the window)"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Build the server
    Build(builder::Options),
    /// Measure startup and load, and write a PDF report
    Bench(Box<bench::Options>),
    /// Ping a server once and print its status
    Ping {
        #[arg(default_value = "127.0.0.1")]
        host: String,
        #[arg(default_value_t = 25565)]
        port: u16,
    },
    /// Generate src/net/versions from installed vanilla clients
    Datagen {
        /// Version folder names in .minecraft/versions, such as 26.3
        #[arg(required = true)]
        versions: Vec<String>,
        /// The .minecraft folder
        #[arg(long)]
        minecraft: Option<PathBuf>,
        /// Java executable (26.x needs Java 25)
        #[arg(long, default_value = "java")]
        java: PathBuf,
    },
    /// Write the placeholder server icon
    Icon {
        /// Default: server-icon.png in the repository
        output: Option<PathBuf>,
    },
}

/// The kilocore repository: two levels above this crate.
fn repo_root() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    dir.ancestors().nth(2).unwrap_or(dir).to_path_buf()
}

fn main() -> anyhow::Result<()> {
    let root = repo_root();
    let ctx = Ctx::stdout();
    match Cli::parse().command {
        None => gui::run(root),
        Some(Cmd::Build(o)) => builder::run(&root, &o, &ctx).map(drop),
        Some(Cmd::Bench(o)) => bench::run(&root, &o, &ctx).map(drop),
        Some(Cmd::Ping { host, port }) => bench::ping(&host, port, 777, &ctx),
        Some(Cmd::Datagen {
            versions,
            minecraft,
            java,
        }) => {
            for version in versions {
                let mut o = datagen::Options::defaults(&root);
                o.version = version;
                o.java = java.clone();
                if let Some(dir) = &minecraft {
                    o.minecraft_dir = dir.clone();
                }
                datagen::run(&o, &mut |l| ctx.log(l))?;
            }
            Ok(())
        }
        Some(Cmd::Icon { output }) => {
            let path = output.unwrap_or_else(|| root.join("server-icon.png"));
            icon::write(&path)?;
            ctx.log(format!("wrote {}", path.display()));
            Ok(())
        }
    }
}
