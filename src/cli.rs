use std::io::{self, Write};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::{
    app::{App, BundleId},
    database::{self, Change},
    service::{self, Scope},
};

#[derive(Parser)]
#[command(version, about, after_help = service::help())]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Record an allow decision using the installed app's signature.
    Allow(Target<App>),
    /// Record a deny decision using the installed app's signature.
    Deny(Target<App>),
    /// Remove a decision so the app can ask again.
    Reset(Target<BundleId>),
    /// Show stored bundle-ID decisions from both databases by default.
    List {
        /// Filter by exact bundle identifier.
        app: Option<BundleId>,
        /// Read only the current user's database.
        #[arg(long, conflicts_with = "system")]
        user: bool,
        /// Read only the system database.
        #[arg(long)]
        system: bool,
    },
}

#[derive(Args)]
struct Target<T: std::str::FromStr<Err = String> + Clone + Send + Sync + 'static> {
    /// Supported permission name or full kTCCService identifier (see tccctl --help).
    #[arg(value_parser = service::resolve)]
    perm: (&'static str, Scope),
    /// Bundle ID, or a .app path for allow and deny (e.g. ./Example.app).
    app: T,
    /// Validate arguments and print the plan without opening a database.
    #[arg(long)]
    dry_run: bool,
}

impl Cli {
    pub fn run(self) -> Result<()> {
        let ((service, scope), BundleId(app), dry_run, change) = match self.command {
            Command::Allow(target) => {
                let (id, requirement) = target.app.verify()?;
                (target.perm, id, target.dry_run, Change::Allow(requirement))
            }
            Command::Deny(target) => {
                let (id, requirement) = target.app.verify()?;
                (target.perm, id, target.dry_run, Change::Deny(requirement))
            }
            Command::Reset(target) => (target.perm, target.app, target.dry_run, Change::Reset),
            Command::List { app, user, system } => {
                let scopes: &[Scope] = if user {
                    &[Scope::User]
                } else if system {
                    &[Scope::System]
                } else {
                    &[Scope::User, Scope::System]
                };
                return list(scopes, app.as_ref().map(|BundleId(id)| id.as_str()));
            }
        };

        let path = scope.path()?;
        let action = match change {
            Change::Allow(_) => "allow",
            Change::Deny(_) => "deny",
            Change::Reset => "reset",
        };
        if dry_run {
            println!(
                "Dry run: {action} {service} {app} ({scope}, {})",
                path.display()
            );
            return Ok(());
        }

        let changed = database::apply(&path, service, &app, change).with_context(|| {
            format!(
                "could not {action} {service} for {app} in {}",
                path.display()
            )
        })?;
        let outcome = if changed { "updated" } else { "unchanged" };
        println!("{scope} database {outcome}: {action} {service} {app}");
        Ok(())
    }
}

fn list(scopes: &[Scope], app: Option<&str>) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "DATABASE\tAPP\tSERVICE\tDECISION")?;
    for scope in scopes {
        let path = scope.path()?;
        let entries = database::list(&path, app).with_context(|| {
            format!("could not list the {scope} database at {}", path.display())
        })?;
        for entry in entries {
            writeln!(
                out,
                "{scope}\t{}\t{}\t{}",
                entry.app, entry.service, entry.decision
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn command_layout_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn changes_take_a_permission_and_one_app() {
        for command in ["allow", "deny", "reset"] {
            let args = ["tccctl", command, "camera", "org.example.App"];
            assert!(Cli::try_parse_from(args).is_ok());
            assert!(Cli::try_parse_from(args.into_iter().chain(["anchor apple"])).is_err());
        }
    }

    #[test]
    fn allow_and_deny_distinguish_paths_from_bundle_ids() {
        for command in ["allow", "deny"] {
            for value in [
                "com.example.app",
                "Example.app",
                "./Example.app",
                "/nix/store/My App.app",
            ] {
                let cli = Cli::try_parse_from(["tccctl", command, "camera", value]).unwrap();
                let (Command::Allow(target) | Command::Deny(target)) = cli.command else {
                    panic!("expected allow or deny");
                };
                match value {
                    "com.example.app" | "Example.app" => {
                        assert!(matches!(target.app, App::BundleId(BundleId(id)) if id == value))
                    }
                    _ => assert!(
                        matches!(target.app, App::Path(path) if path == std::path::Path::new(value))
                    ),
                }
            }
            for extra in ["./Example.app", "--app-path"] {
                assert!(
                    Cli::try_parse_from(["tccctl", command, "camera", "org.example.App", extra])
                        .is_err()
                );
            }
        }
    }

    #[test]
    fn dry_run_verifies_the_requested_path_without_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("Missing.app");
        for command in ["allow", "deny"] {
            let cli = Cli::try_parse_from([
                "tccctl",
                command,
                "camera",
                missing.to_str().unwrap(),
                "--dry-run",
            ])
            .unwrap();
            let error = cli.run().unwrap_err();
            assert!(error.to_string().contains(&missing.display().to_string()));
        }
    }

    #[test]
    fn reset_and_list_reject_paths() {
        for path in ["./Example.app", "/Applications/Example.app"] {
            assert!(Cli::try_parse_from(["tccctl", "reset", "camera", path]).is_err());
            assert!(Cli::try_parse_from(["tccctl", "list", path]).is_err());
        }
    }

    #[test]
    fn database_filters_are_exclusive_to_list() {
        for flag in ["--user", "--system"] {
            assert!(Cli::try_parse_from(["tccctl", "list", flag, "org.example.App"]).is_ok());
            for command in ["allow", "deny", "reset"] {
                let app = "org.example.App";
                assert!(Cli::try_parse_from(["tccctl", flag, command, "camera", app]).is_err());
                assert!(Cli::try_parse_from(["tccctl", command, "camera", app, flag]).is_err());
            }
        }
        assert!(Cli::try_parse_from(["tccctl", "list", "--user", "--system"]).is_err());
    }

    #[test]
    fn reject_unmapped_services_before_app_lookup() {
        for command in ["allow", "deny", "reset"] {
            assert!(
                Cli::try_parse_from(["tccctl", command, "kTCCServiceExample", "org.example.App"])
                    .is_err()
            );
        }
    }

    #[test]
    fn reject_invalid_apps() {
        for invalid in ["", "/Applications/App.app", "a..b", "some app", "*"] {
            assert!(Cli::try_parse_from(["tccctl", "list", invalid]).is_err());
        }
    }
}
