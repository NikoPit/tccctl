use std::{
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;

use crate::vm::Guest;

const OBSERVATION_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Permission {
    Camera,
    Microphone,
    Accessibility,
}

impl Permission {
    fn database(self) -> (&'static str, &'static str) {
        match self {
            Self::Camera => ("user", "kTCCServiceCamera"),
            Self::Microphone => ("user", "kTCCServiceMicrophone"),
            Self::Accessibility => ("system", "kTCCServiceAccessibility"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Allow,
    Deny,
    Reset,
}

impl Decision {
    fn command(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Reset => "reset",
        }
    }

    fn expected(self, permission: Permission) -> &'static str {
        match (permission, self) {
            (Permission::Accessibility, Self::Allow) => "true",
            (Permission::Accessibility, _) => "false",
            (_, Self::Allow) => "authorized",
            (_, Self::Deny) => "denied",
            (_, Self::Reset) => "notDetermined",
        }
    }
}

// Launch Services attributes these queries to the signed app. A new process
// and output file each time prevent stale observations across transitions.
const QUERY: &str = r#"
cd "$HOME/Applications/tccctl-vm-tests"
output=$(/usr/bin/mktemp)
trap 'rm -f "$output"' EXIT
/usr/bin/open -n -g -W --stdout "$output" "$PWD/TCCProbe.app" --args "$@"
/bin/cat "$output"
"#;

// Only system-database mutations require the guest's administrator rights.
const CLI: &str = r#"
cd "$HOME/Applications/tccctl-vm-tests"
if [ "$2" = accessibility ]; then
    exec /usr/bin/sudo -n ./tccctl "$@"
fi
exec ./tccctl "$@"
"#;

fn saved_decision<'a>(table: &'a str, id: &str, permission: Permission) -> Result<Option<&'a str>> {
    let (scope, service) = permission.database();
    let mut lines = table.lines();
    ensure!(
        lines.next() == Some("DATABASE\tAPP\tSERVICE\tDECISION"),
        "unexpected list output: {table:?}"
    );
    let mut saved = None;
    for row in lines {
        let fields = row.split('\t').collect::<Vec<_>>();
        let [database, app, name, decision] = fields.as_slice() else {
            bail!("invalid list row: {row:?}");
        };
        ensure!(*database == scope && *app == id, "unexpected row: {row:?}");
        if *name == service {
            ensure!(saved.is_none(), "multiple decisions for {service}");
            saved = Some(*decision);
        }
    }
    Ok(saved)
}

fn check(guest: &Guest, id: &str, permission: Permission, change: Option<Decision>) -> Result<()> {
    // AXIsProcessTrusted can create a denial. Inspect the row before asking
    // the API, both for the pristine initial state and after reset.
    let (scope, _) = permission.database();
    let table = guest
        .exec(CLI, &["list", &format!("--{scope}"), id])
        .context("running list")?;
    let saved = saved_decision(&table, id, permission)?;
    let expected_row = change
        .filter(|d| *d != Decision::Reset)
        .map(Decision::command);
    ensure!(
        saved == expected_row,
        "expected list entry {expected_row:?}, got {saved:?}"
    );
    if change.is_none() && permission == Permission::Accessibility {
        println!("  No saved accessibility decision");
        return Ok(());
    }

    let expected = change.unwrap_or(Decision::Reset).expected(permission);
    let name = permission.to_possible_value().unwrap();
    let start = Instant::now();
    let mut retrying = false;
    loop {
        let result = guest.exec(QUERY, &[name.get_name()])?;
        let observed = result.trim();
        if observed == expected {
            println!("  {permission:?}: {observed} ({:.1?})", start.elapsed());
            return Ok(());
        }
        ensure!(
            start.elapsed() < OBSERVATION_TIMEOUT,
            "expected {expected}, got {observed:?} (list entry: {saved:?})"
        );
        if !retrying {
            eprintln!("  {permission:?}: observed {observed:?}, waiting for {expected}");
            retrying = true;
        }
        thread::sleep(Duration::from_millis(500));
    }
}

fn lifecycle(guest: &Guest, id: &str, permission: Permission) -> Result<()> {
    use Decision::*;

    let name = permission.to_possible_value().unwrap();
    println!("{}: initial state", name.get_name());
    check(guest, id, permission, None).context("checking initial state")?;

    // Reset from granted so a no-op reset also fails the boolean AX check.
    for change in [Allow, Allow, Deny, Allow, Reset] {
        let action = change.command();
        let response = guest
            .exec(CLI, &[action, name.get_name(), id])
            .with_context(|| format!("running {action}"))?;
        println!("  {}", response.trim());
        check(guest, id, permission, Some(change)).with_context(|| format!("checking {action}"))?;
    }
    Ok(())
}

pub fn run(guest: &Guest, filter: Option<Permission>) -> Result<()> {
    let bundle = guest.exec(QUERY, &[]).context("registering TCCProbe")?;
    let id = bundle.trim();
    ensure!(
        !id.is_empty() && !id.starts_with('-'),
        "invalid probe bundle ID"
    );
    let mut failures = Vec::new();
    for &permission in Permission::value_variants() {
        if filter.is_some_and(|selected| selected != permission) {
            continue;
        }
        match lifecycle(guest, id, permission) {
            Ok(()) => println!("PASS {permission:?}"),
            Err(error) => {
                eprintln!("FAIL {permission:?}: {error:#}");
                failures.push(permission);
            }
        }
    }
    ensure!(
        failures.is_empty(),
        "failed permission checks: {failures:?}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_distinguishes_denial_from_reset_and_rejects_bad_output() {
        let header = "DATABASE\tAPP\tSERVICE\tDECISION\n";
        let row = "system\torg.example.Probe\tkTCCServiceAccessibility\tdeny\n";
        let table = format!("{header}{row}");
        fn decision(table: &str) -> Result<Option<&str>> {
            saved_decision(table, "org.example.Probe", Permission::Accessibility)
        }
        assert_eq!(decision(&table).unwrap(), Some("deny"));
        assert_eq!(decision(header).unwrap(), None);
        assert!(decision("").is_err());
        assert!(decision(&format!("{header}incomplete")).is_err());
        assert!(decision(&format!("{table}{row}")).is_err());
    }

    #[test]
    fn list_checks_the_app_and_database_and_ignores_other_services() {
        let table = "DATABASE\tAPP\tSERVICE\tDECISION\nuser\tapp\tkTCCServiceCamera\tallow\n";
        assert_eq!(
            saved_decision(table, "app", Permission::Camera).unwrap(),
            Some("allow")
        );
        assert_eq!(
            saved_decision(table, "app", Permission::Microphone).unwrap(),
            None
        );
        assert!(saved_decision(table, "other", Permission::Camera).is_err());
        assert!(saved_decision(table, "app", Permission::Accessibility).is_err());
    }

    #[test]
    fn only_media_apis_distinguish_reset_from_denial() {
        for &permission in Permission::value_variants() {
            assert_ne!(
                Decision::Deny.expected(permission),
                Decision::Allow.expected(permission)
            );
            assert_eq!(
                Decision::Deny.expected(permission) == Decision::Reset.expected(permission),
                permission == Permission::Accessibility
            );
        }
    }
}
