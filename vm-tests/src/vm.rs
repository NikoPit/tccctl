use std::{
    fs::File,
    io::{Read, Seek},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use sandbox_jail::{Policy, vm::Vm};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
const EXEC_TIMEOUT: Duration = Duration::from_secs(30);

// Guest Agent readiness alone does not guarantee a logged-in GUI session.
const READY: &str = r#"
[ "$(id -u)" != 0 ] && [ "$(id -u)" = "$(stat -f %u /dev/console)" ] || exit 1
sw_vers -productVersion
"#;

// Send an archive over the Guest Agent connection. No host paths are mounted.
const INSTALL: &str = r#"
mkdir -p "$HOME/Applications"
cd "$HOME/Applications"
mkdir tccctl-vm-tests
cd tccctl-vm-tests
/usr/bin/tar -xf -
/usr/bin/codesign --verify --strict TCCProbe.app
./tccctl --version
"#;

pub struct Guest(Vm);

impl Guest {
    pub fn start(base: &str, archive: &Path) -> Result<Self> {
        let archive = File::open(archive).context("opening the guest archive")?;
        // Unwind normally on interruption so sandbox-jail can drop the clone.
        ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
        println!("Starting a temporary clone of {base}");
        let guest = Self(Vm::tart(base, &Policy::default()).context("starting Tart")?);
        println!("Guest Agent ready on {}", guest.0.name());
        guest.wait_for_login()?;
        let version = run(guest.shell(INSTALL, &[]).stdin(archive), EXEC_TIMEOUT)
            .context("installing the test app and CLI")?;
        println!("Installed {}", version.trim());
        Ok(guest)
    }

    fn shell(&self, script: &str, args: &[&str]) -> Command {
        let mut cmd = self
            .0
            .command(Path::new("/"), &["/bin/sh", "-euc", script, "vm-tests"]);
        cmd.args(args).stdin(Stdio::null());
        cmd
    }

    pub fn exec(&self, script: &str, args: &[&str]) -> Result<String> {
        run(&mut self.shell(script, args), EXEC_TIMEOUT)
    }

    fn wait_for_login(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            match run(&mut self.shell(READY, &[]), Duration::from_secs(5)) {
                Ok(version) => {
                    println!("Guest ready: macOS {}", version.trim());
                    return Ok(());
                }
                Err(error) if INTERRUPTED.load(Ordering::Relaxed) || Instant::now() >= deadline => {
                    return Err(error).context("waiting for GUI login");
                }
                Err(_) => thread::sleep(Duration::from_secs(1)),
            }
        }
    }
}

// Capture both streams without filling a pipe while polling for cancellation.
fn run(cmd: &mut Command, timeout: Duration) -> Result<String> {
    ensure!(!INTERRUPTED.load(Ordering::Relaxed), "interrupted");
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut child = cmd
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .spawn()
        .context("running guest command")?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            let mut output = String::new();
            let stream = if status.success() {
                &mut stdout
            } else {
                &mut stderr
            };
            stream.rewind()?;
            stream.read_to_string(&mut output)?;
            ensure!(
                status.success(),
                "guest command failed ({status}): {}",
                output.trim()
            );
            return Ok(output);
        }
        let interrupted = INTERRUPTED.load(Ordering::Relaxed);
        if interrupted || Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            ensure!(!interrupted, "interrupted");
            bail!("guest command timed out after {timeout:?}");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_commands_time_out() {
        let error = run(
            Command::new("/bin/sleep").arg("10"),
            Duration::from_millis(50),
        )
        .unwrap_err();
        assert!(error.to_string().contains("timed out"));
    }
}
