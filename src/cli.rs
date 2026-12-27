use std::{
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};

use crate::{
    app, csreq,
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
    Allow(SignedTarget),
    /// Record a deny decision using the installed app's signature.
    Deny(SignedTarget),
    /// Remove a decision so the app can ask again.
    Reset(Target),
    /// Show stored bundle-ID decisions from both databases by default.
    List {
        /// Filter by exact bundle identifier.
        #[arg(value_parser = bundle_id)]
        app: Option<String>,
        /// Read only the current user's database.
        #[arg(long, conflicts_with = "system")]
        user: bool,
        /// Read only the system database.
        #[arg(long)]
        system: bool,
    },
}

#[derive(Args)]
struct SignedTarget {
    #[command(flatten)]
    target: Target,
    /// Verify this .app bundle instead of looking it up via Launch Services.
    #[arg(long, value_name = "PATH")]
    app_path: Option<PathBuf>,
}

impl SignedTarget {
    fn requirement(&self) -> Result<Vec<u8>> {
        let app = &self.target.app;
        let paths = app::resolve(app, self.app_path.as_deref())?;
        unique_requirement(app, paths.iter().map(|path| csreq::for_app(path)))
    }
}

fn unique_requirement(
    app: &str,
    mut requirements: impl Iterator<Item = Result<Vec<u8>>>,
) -> Result<Vec<u8>> {
    let first = requirements
        .next()
        .with_context(|| format!("no installed app found for {app}"))??;
    for other in requirements {
        ensure!(
            other? == first,
            "installed copies of {app} have different signing requirements"
        );
    }
    Ok(first)
}

#[derive(Args)]
struct Target {
    /// Supported permission name or full kTCCService identifier (see tccctl --help).
    #[arg(value_parser = service::resolve)]
    perm: (&'static str, Scope),
    /// App bundle identifier, e.g. org.example.App.
    #[arg(value_parser = bundle_id)]
    app: String,
    /// Validate arguments and print the plan without opening a database.
    #[arg(long)]
    dry_run: bool,
}

fn bundle_id(value: &str) -> Result<String, String> {
    if value.split('.').all(|part| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        Ok(value.to_owned())
    } else {
        Err("expected a bundle identifier such as org.example.App".into())
    }
}

impl Cli {
    pub fn run(self) -> Result<()> {
        let (target, change) = match &self.command {
            Command::Allow(signed) => (&signed.target, Change::Allow(signed.requirement()?)),
            Command::Deny(signed) => (&signed.target, Change::Deny(signed.requirement()?)),
            Command::Reset(target) => (target, Change::Reset),
            Command::List { app, user, system } => {
                let scopes: &[Scope] = if *user {
                    &[Scope::User]
                } else if *system {
                    &[Scope::System]
                } else {
                    &[Scope::User, Scope::System]
                };
                return list(scopes, app.as_deref());
            }
        };

        let (service, scope) = target.perm;
        let path = scope.path()?;
        let app = &target.app;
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

        let changed = database::apply(&path, service, app, change).with_context(|| {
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
    fn lookup_requires_a_consistent_signing_identity() {
        let app = "org.example.App";
        assert!(unique_requirement(app, std::iter::empty()).is_err());
        assert_eq!(
            unique_requirement(app, [Ok(vec![1]), Ok(vec![1])].into_iter()).unwrap(),
            vec![1]
        );
        assert!(unique_requirement(app, [Ok(vec![1]), Ok(vec![2])].into_iter()).is_err());
        assert!(
            unique_requirement(
                app,
                [Ok(vec![1]), Err(anyhow::anyhow!("invalid signature"))].into_iter()
            )
            .is_err()
        );
    }

    #[test]
    fn command_layout_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn changes_take_only_a_permission_and_bundle_id() {
        for command in ["allow", "deny", "reset"] {
            let args = ["tccctl", command, "camera", "org.example.App"];
            assert!(Cli::try_parse_from(args).is_ok());
            assert!(Cli::try_parse_from(args.into_iter().chain(["anchor apple"])).is_err());
        }
    }

    #[test]
    fn app_path_is_optional_for_allow_and_deny() {
        let path = "/nix/store/example/My App.app";
        for command in ["allow", "deny"] {
            let args = ["tccctl", command, "camera", "org.example.App"];
            for expected in [None, Some(path)] {
                let extra = expected.into_iter().flat_map(|p| ["--app-path", p]);
                let cli = Cli::try_parse_from(args.into_iter().chain(extra)).unwrap();
                let (Command::Allow(signed) | Command::Deny(signed)) = cli.command else {
                    panic!("expected a signed target");
                };
                assert_eq!(signed.app_path, expected.map(PathBuf::from));
            }
            assert!(Cli::try_parse_from(args.into_iter().chain(["--app-path"])).is_err());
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
                "com.apple.TextEdit",
                "--dry-run",
                "--app-path",
                missing.to_str().unwrap(),
            ])
            .unwrap();
            let error = cli.run().unwrap_err();
            assert!(error.to_string().contains(&missing.display().to_string()));
        }
    }

    #[test]
    fn reset_and_list_reject_app_path() {
        for args in [vec!["tccctl", "reset", "camera"], vec!["tccctl", "list"]] {
            assert!(
                Cli::try_parse_from(args.into_iter().chain([
                    "org.example.App",
                    "--app-path",
                    "App.app"
                ]))
                .is_err()
            );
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
