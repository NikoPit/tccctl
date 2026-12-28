use std::io::{self, Write};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::{
    csreq,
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
    Allow(Target),
    /// Record a deny decision using the installed app's signature.
    Deny(Target),
    /// Remove a decision so the app can ask again.
    Reset(Target),
    /// Show stored bundle-ID decisions from both databases by default.
    List {
        /// Filter by exact bundle identifier or app path.
        #[arg(value_name = "BUNDLE_ID | APP_PATH", value_parser = app)]
        app: Option<csreq::App>,
        /// Read only the current user's database.
        #[arg(long, conflicts_with = "system")]
        user: bool,
        /// Read only the system database.
        #[arg(long)]
        system: bool,
    },
}

#[derive(Args)]
struct Target {
    /// Supported permission name or full kTCCService identifier (see tccctl --help).
    #[arg(value_parser = service::resolve)]
    perm: (&'static str, Scope),
    /// App bundle identifier or path to an .app bundle.
    #[arg(value_name = "BUNDLE_ID | APP_PATH", value_parser = app)]
    app: csreq::App,
    /// Validate arguments and print the plan without opening a database.
    #[arg(long)]
    dry_run: bool,
}

fn app(value: &str) -> Result<csreq::App, String> {
    let path = std::path::PathBuf::from(value);
    // A bare .app name can also be a valid bundle ID. Prefer an existing path,
    // and use ./App.app to explicitly select a nonexistent relative path.
    if value.contains('/') || (value.ends_with(".app") && path.exists()) {
        Ok(csreq::App::Path(path))
    } else {
        bundle_id(value).map(csreq::App::BundleId)
    }
}

fn bundle_id(value: &str) -> Result<String, String> {
    if value.split('.').all(|part| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        Ok(value.to_owned())
    } else {
        Err("expected a bundle identifier such as org.example.App or an app path such as /Applications/App.app".into())
    }
}

impl Cli {
    pub fn run(self) -> Result<()> {
        let (target, app, change) = match &self.command {
            Command::Allow(target) => {
                let resolved = csreq::for_app(&target.app)?;
                (target, resolved.bundle_id, Change::Allow(resolved.csreq))
            }
            Command::Deny(target) => {
                let resolved = csreq::for_app(&target.app)?;
                (target, resolved.bundle_id, Change::Deny(resolved.csreq))
            }
            Command::Reset(target) => {
                let app = csreq::bundle_id(&target.app)?;
                (target, app, Change::Reset)
            }
            Command::List { app, user, system } => {
                let scopes: &[Scope] = if *user {
                    &[Scope::User]
                } else if *system {
                    &[Scope::System]
                } else {
                    &[Scope::User, Scope::System]
                };
                let app = app.as_ref().map(csreq::bundle_id).transpose()?;
                return list(scopes, app.as_deref());
            }
        };

        let (service, scope) = target.perm;
        let path = scope.path()?;
        let action = match change {
            Change::Allow(_) => "allow",
            Change::Deny(_) => "deny",
            Change::Reset => "reset",
        };
        if target.dry_run {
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
    fn changes_take_a_permission_and_app_target() {
        for command in ["allow", "deny", "reset"] {
            for app in [
                "org.example.App",
                "/Applications/App.app",
                "./App.app",
                "App.app",
            ] {
                let args = ["tccctl", command, "camera", app];
                assert!(Cli::try_parse_from(args).is_ok());
                assert!(Cli::try_parse_from(args.into_iter().chain(["anchor apple"])).is_err());
            }
        }
    }

    #[test]
    fn database_filters_are_exclusive_to_list() {
        for flag in ["--user", "--system"] {
            for app in ["org.example.App", "/Applications/App.app"] {
                assert!(Cli::try_parse_from(["tccctl", "list", flag, app]).is_ok());
            }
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
        for invalid in ["", "a..b", "some app", "*"] {
            assert!(Cli::try_parse_from(["tccctl", "list", invalid]).is_err());
        }
    }
}
