use std::{fs, os::unix::fs::PermissionsExt, process::Command};

use tempfile::TempDir;

// Give sandbox-jail a private PATH in the child. Never run the guest scripts.
fn fixture() -> (TempDir, Command) {
    let dir = tempfile::tempdir().unwrap();
    let tart = dir.path().join("tart");
    fs::write(
        &tart,
        r#"#!/bin/sh
set -eu
case "$1" in
    --version) echo 2.42.0 ;;
    clone)
        echo "clone $2 $3" >> log
        test "$2" != missing
        ;;
    run)
        while [ ! -f stopped ]; do /bin/sleep 0.05; done
        ;;
    get) echo '{"os":"darwin"}' ;;
    exec)
        case "$*" in
            *sw_vers*) echo 26.6.2 ;;
            *'/usr/bin/tar -xf -'*)
                /bin/cat > uploaded
                echo "guest installation error" >&2
                exit 3
                ;;
        esac
        ;;
    stop) echo "stop $2" >> log; : > stopped ;;
    delete) echo "delete $2" >> log ;;
    *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&tart, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join("image"), "base\n").unwrap();
    fs::write(dir.path().join("guest.tar"), b"guest payload").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vm-tests"));
    cmd.current_dir(dir.path())
        .env("TCCCTL_VM_ENV", dir.path())
        .env("HOME", dir.path())
        .env("PATH", dir.path());
    (dir, cmd)
}

#[test]
fn failed_install_uploads_stdin_reports_stderr_and_drops_the_clone() {
    let (dir, mut cmd) = fixture();
    let output = cmd.output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("guest installation error"));
    assert_eq!(
        fs::read(dir.path().join("uploaded")).unwrap(),
        b"guest payload"
    );
    let log = fs::read_to_string(dir.path().join("log")).unwrap();
    let name = log
        .lines()
        .next()
        .unwrap()
        .strip_prefix("clone base ")
        .unwrap();
    assert_ne!(name, "base");
    assert_eq!(
        log,
        format!("clone base {name}\nstop {name}\ndelete {name}\n")
    );
}

#[test]
fn failed_clone_never_stops_or_deletes_a_vm() {
    let (dir, mut cmd) = fixture();
    let output = cmd.args(["--base", "missing"]).output().unwrap();
    assert!(!output.status.success());
    let log = fs::read_to_string(dir.path().join("log")).unwrap();
    assert!(log.starts_with("clone missing "));
    assert_eq!(log.lines().count(), 1);
}

#[test]
fn invalid_base_fails_before_tart_is_called() {
    let (dir, mut cmd) = fixture();
    let output = cmd.arg("--base=--overwrite").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid base VM name"));
    assert!(!dir.path().join("log").exists());
}
