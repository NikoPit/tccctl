mod probe;
mod vm;

use std::{
    env, fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use clap::Parser;

use probe::Permission;

/// Check tccctl against macOS permission APIs in a disposable headless Tart VM.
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
}

fn main() -> Result<()> {
    let options = Options::parse();

    // Cargo builds run the same binary inside the packaged runner's environment.
    // Replace this process so interrupts reach the runner directly.
    let Some(env) = env::var_os("TCCCTL_VM_ENV") else {
        let error = Command::new("nix")
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
            .args(["run", ".#vm-test-env", "--"])
            .arg(env::current_exe()?)
            .args(env::args_os().skip(1))
            .exec();
        return Err(error).context("starting the Nix VM test environment");
    };
    let env = PathBuf::from(env);
    let image = fs::read_to_string(env.join("image"))?;
    let base = options.base.as_deref().unwrap_or(image.trim());
    ensure!(
        !base.is_empty() && !base.starts_with('-'),
        "invalid base VM name"
    );

    let guest = vm::Guest::start(base, &env.join("guest.tar"))?;
    probe::run(&guest, options.filter)
}
