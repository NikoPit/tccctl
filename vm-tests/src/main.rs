mod probe;
mod vm;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use clap::Parser;

use probe::Permission;

/// Check tccctl against macOS permission APIs in a disposable Tart VM.
///
/// The first run downloads the pinned macOS image (about 27 GB) unless
/// --base names an existing local VM. The original image is never booted.
#[derive(Parser)]
struct Options {
    /// Clone a different local Tart VM or OCI image.
    #[arg(long)]
    base: Option<String>,
    /// Run just one permission. By default, test all three.
    #[arg(long, value_enum)]
    filter: Option<Permission>,
    /// Keep the stopped clone for inspection, even on failure.
    #[arg(long)]
    keep: bool,
    /// Display the VM window instead of running headless.
    #[arg(long)]
    gui: bool,
}

// The packaged runner references its Nix inputs directly. For 'cargo vm-tests',
// keep an out-link alive for the duration of this run.
fn environment(work: &Path) -> Result<PathBuf> {
    if let Some(path) = option_env!("TCCCTL_VM_ENV") {
        return Ok(path.into());
    }
    let link = work.join("env");
    let status = Command::new("nix")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
        .args(["build", ".#vm-test-env", "--out-link"])
        .arg(&link)
        .status()
        .context("could not run nix to build the guest tools")?;
    ensure!(status.success(), "guest build failed ({status})");
    Ok(link)
}

fn main() -> Result<()> {
    let options = Options::parse();
    let work = tempfile::Builder::new()
        .prefix("tccctl-")
        .rand_bytes(12)
        .tempdir()?;
    let name = work.path().file_name().unwrap().to_str().unwrap();
    let env = environment(work.path())?;
    let image = fs::read_to_string(env.join("image"))?;
    let base = options.base.as_deref().unwrap_or(image.trim());
    ensure!(
        !base.is_empty() && !base.starts_with('-'),
        "invalid base VM name"
    );

    vm::handle_interrupts()?;
    vm::run(&env, base, name, &options, |guest| {
        probe::run(guest, options.filter)
    })
}
