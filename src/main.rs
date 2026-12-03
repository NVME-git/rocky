use clap::Parser;
use colored::Colorize;
use rocky::{cli::Cli, commands};

fn main() {
    let cli = Cli::parse();
    if let Err(e) = commands::run(cli) {
        eprintln!("{} {e:#}", "error:".red().bold());
        std::process::exit(1);
    }
}
