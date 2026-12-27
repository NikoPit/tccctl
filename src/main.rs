mod app;
mod cli;
mod csreq;
mod database;
mod service;

use anyhow::Result;
use clap::Parser;

fn main() -> Result<()> {
    cli::Cli::parse().run()
}
