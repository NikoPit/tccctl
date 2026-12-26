use std::{
    fs::File,
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};

use crate::Options;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
const BOOT_TIMEOUT: Duration = Duration::from_secs(180);
const EXEC_TIMEOUT: Duration = Duration::from_secs(30);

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

pub struct Guest {
    tart: PathBuf,
    name: String,
}

impl Guest {
    fn command(&self, action: &str) -> Command {
        let mut command = Command::new(&self.tart);
        command
            .arg(action)
            .env("TART_NO_AUTO_PRUNE", "1")
            .stdin(Stdio::null());
        command
    }

    fn shell(
        &self,
        script: &str,
        args: &[&str],
        input: Option<File>,
        timeout: Duration,
    ) -> Result<String> {
        ensure!(!interrupted(), "interrupted");
        let mut cmd = self.command("exec");
        if let Some(file) = input {
            cmd.arg("-i").stdin(file);
        }
        cmd.args([&self.name, "/bin/sh", "-euc", script, "vm-tests"])
            .args(args);
        let mut stdout = tempfile::tempfile()?;
        let mut stderr = tempfile::tempfile()?;
        let mut child = cmd
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
            .spawn()?;
        let status = wait(&mut child, timeout, true)?;
        if !status.success() {
            bail!("tart exec failed ({status}): {}", read(&mut stderr)?.trim());
        }
        read(&mut stdout)
    }

    pub fn exec(&self, script: &str, args: &[&str]) -> Result<String> {
        self.shell(script, args, None, EXEC_TIMEOUT)
    }

    fn wait_for_login(&self, process: &mut Child) -> Result<()> {
        let deadline = Instant::now() + BOOT_TIMEOUT;
        loop {
            if let Some(status) = process.try_wait()? {
                bail!("tart run exited before login ({status})");
            }
            match self.shell(READY, &[], None, Duration::from_secs(5)) {
                Ok(version) => {
                    println!("Guest ready: macOS {}", version.trim());
                    return Ok(());
                }
                Err(error) if interrupted() || Instant::now() >= deadline => {
                    return Err(error).context("waiting for auto-login and the Tart Guest Agent");
                }
                Err(_) => thread::sleep(Duration::from_secs(1)),
            }
        }
    }

    fn boot(&self, gui: bool) -> Result<Child> {
        let mut cmd = self.command("run");
        cmd.args(["--no-audio", "--no-clipboard", "--no-usb-accessories"]);
        if !gui {
            cmd.arg("--no-graphics");
        }
        cmd.arg(&self.name).spawn().context("starting Tart")
    }

    fn stop(&self, process: &mut Child) -> Result<()> {
        if let Some(status) = process.try_wait()? {
            bail!("tart run exited unexpectedly ({status})");
        }
        let stopped = self
            .command("stop")
            .args(["--timeout", "10", &self.name])
            .spawn()
            .context("stopping Tart")
            .and_then(|mut child| wait(&mut child, Duration::from_secs(20), false));
        // Reap the foreground 'tart run' before deleting its disk, even when
        // 'tart stop' failed or the guest did not shut down cleanly.
        wait(process, Duration::from_secs(10), false)?;
        ensure!(stopped?.success(), "tart stop failed for {}", self.name);
        Ok(())
    }
}

fn read(file: &mut File) -> Result<String> {
    file.rewind()?;
    let mut buffer = String::new();
    file.read_to_string(&mut buffer)?;
    Ok(buffer)
}

fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

fn wait(child: &mut Child, timeout: Duration, cancellable: bool) -> Result<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if (cancellable && interrupted()) || Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            ensure!(!cancellable || !interrupted(), "interrupted");
            bail!("process timed out after {timeout:?}");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

// Arm cleanup only after Tart confirms that we own a new clone.
struct Session<'a> {
    guest: &'a Guest,
    process: Option<Child>,
    delete: bool,
}

impl Session<'_> {
    fn cleanup(&mut self) -> Result<()> {
        let stopped = match self.process.take() {
            Some(mut child) => self.guest.stop(&mut child),
            None => Ok(()),
        };
        if std::mem::take(&mut self.delete) {
            let name = &self.guest.name;
            let status = self
                .guest
                .command("delete")
                .arg(name)
                .status()
                .with_context(|| format!("deleting {name}"))?;
            ensure!(status.success(), "failed to delete {name} ({status})");
        }
        stopped
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            eprintln!("VM cleanup failed: {error:#}");
        }
    }
}

pub fn run(
    env: &Path,
    base: &str,
    name: &str,
    options: &Options,
    tests: impl FnOnce(&Guest) -> Result<()>,
) -> Result<()> {
    let guest = Guest {
        tart: env.join("tart"),
        name: name.into(),
    };
    println!("Cloning {base} as {name}");
    let status = guest
        .command("clone")
        .args([base, name])
        .status()
        .context("running tart clone")?;
    ensure!(status.success(), "tart clone failed ({status})");

    let mut session = Session {
        guest: &guest,
        process: None,
        delete: !options.keep,
    };
    if options.keep {
        println!("Keeping VM {name} after shutdown");
    }
    ensure!(!interrupted(), "interrupted");
    let process = session.process.insert(guest.boot(options.gui)?);
    guest.wait_for_login(process)?;
    let archive = File::open(env.join("guest.tar"))?;
    let version = guest
        .shell(INSTALL, &[], Some(archive), EXEC_TIMEOUT)
        .context("installing the test app and CLI")?;
    println!("Installed {}", version.trim());
    tests(&guest)?;
    session.cleanup()
}

pub fn handle_interrupts() -> Result<()> {
    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::{fs, os::unix::fs::PermissionsExt};

    // A fake Tart CLI records VM operations and never runs the guest scripts.
    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let tart = dir.path().join("tart");
        fs::write(
            &tart,
            r#"#!/bin/sh
set -eu
cd "${0%/*}"
case "$1" in
    clone)
        echo "$*" >> log
        test "$TART_NO_AUTO_PRUNE" = 1
        test "$2" != missing
        ;;
    run)
        echo "$*" >> log
        while [ ! -f stopped ]; do sleep 0.05; done
        ;;
    exec)
        if [ "$2" = -i ]; then
            cat > uploaded
            if [ -f fail-deploy ]; then
                echo "guest installation error" >&2
                exit 3
            fi
            echo "tccctl 0.1.0"
        else
            echo "26.0"
        fi
        ;;
    stop)
        echo "$*" >> log
        touch stopped
        ;;
    delete) echo "$*" >> log ;;
    *) exit 2 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&tart, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.path().join("guest.tar"), b"guest payload").unwrap();
        dir
    }

    #[test]
    fn stops_and_deletes_only_the_clone_on_failure() {
        let dir = fixture();
        let opts = Options::parse_from(["vm-tests"]);
        let error = run(dir.path(), "base", "copy", &opts, |_| bail!("probe failed")).unwrap_err();
        assert_eq!(error.to_string(), "probe failed");
        assert_eq!(
            fs::read(dir.path().join("uploaded")).unwrap(),
            b"guest payload"
        );
        let log = fs::read_to_string(dir.path().join("log")).unwrap();
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            [
                "clone base copy",
                "run --no-audio --no-clipboard --no-usb-accessories --no-graphics copy",
                "stop --timeout 10 copy",
                "delete copy",
            ]
        );
    }

    #[test]
    fn keep_stops_the_clone_without_deleting_it() {
        let dir = fixture();
        let opts = Options::parse_from(["vm-tests", "--keep", "--gui"]);
        run(dir.path(), "base", "copy", &opts, |_| Ok(())).unwrap();
        let log = fs::read_to_string(dir.path().join("log")).unwrap();
        assert!(log.contains("run --no-audio --no-clipboard --no-usb-accessories copy"));
        assert!(log.ends_with("stop --timeout 10 copy\n"));
    }

    #[test]
    fn install_failure_reports_guest_stderr_and_removes_the_clone() {
        let dir = fixture();
        fs::write(dir.path().join("fail-deploy"), "").unwrap();
        let opts = Options::parse_from(["vm-tests"]);
        let error = run(dir.path(), "base", "copy", &opts, |_| unreachable!()).unwrap_err();
        assert!(format!("{error:#}").contains("guest installation error"));
        let log = fs::read_to_string(dir.path().join("log")).unwrap();
        assert!(log.ends_with("stop --timeout 10 copy\ndelete copy\n"));
    }

    #[test]
    fn failed_clone_never_boots_or_deletes_a_vm() {
        let dir = fixture();
        let opts = Options::parse_from(["vm-tests"]);
        assert!(run(dir.path(), "missing", "copy", &opts, |_| unreachable!()).is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("log")).unwrap(),
            "clone missing copy\n"
        );
    }
}
