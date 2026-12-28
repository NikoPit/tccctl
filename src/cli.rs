use std::io::{self, Write};

use anyhow::{Context, Result, bail};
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
    /// Record an allow decision using the installed app's signature or --csreq.
    Allow(ChangeTarget),
    /// Record a deny decision using the installed app's signature or --csreq.
    Deny(ChangeTarget),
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

/// A serialized code signing requirement, decoded from hex. A newtype so clap
/// treats the flag as one value instead of a list of bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SerializedCsreq(Vec<u8>);

#[derive(Args)]
struct ChangeTarget {
    #[command(flatten)]
    target: Target,
    /// Serialized code signing requirement as hex, written to the csreq column
    /// verbatim instead of resolving the installed app's signature. The app
    /// target must be a bundle identifier.
    #[arg(long, value_name = "HEX", value_parser = csreq_hex)]
    csreq: Option<SerializedCsreq>,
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

fn csreq_hex(value: &str) -> Result<SerializedCsreq, String> {
    if value.is_empty() || !value.len().is_multiple_of(2) {
        return Err("expected an even number of hex digits".into());
    }
    value
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |b: u8| (b as char).to_digit(16);
            match (digit(pair[0]), digit(pair[1])) {
                (Some(high), Some(low)) => Ok((high * 16 + low) as u8),
                _ => Err("expected only hex digits (0-9, a-f)".to_owned()),
            }
        })
        .collect::<Result<Vec<u8>, String>>()
        .map(SerializedCsreq)
}

/// Resolve the bundle ID and requirement bytes for an allow/deny target.
/// The returned bool is true when the bytes came from --csreq, which skips app
/// lookup and signature verification entirely.
fn resolve_change(target: &ChangeTarget) -> Result<(String, Vec<u8>, bool)> {
    match &target.csreq {
        Some(SerializedCsreq(bytes)) => {
            let app = match &target.target.app {
                csreq::App::BundleId(identifier) => identifier.clone(),
                csreq::App::Path(_) => {
                    bail!("an app path cannot be used with --csreq; pass a bundle identifier")
                }
            };
            Ok((app, bytes.clone(), true))
        }
        None => {
            let resolved = csreq::for_app(&target.target.app)?;
            Ok((resolved.bundle_id, resolved.csreq, false))
        }
    }
}

impl Cli {
    pub fn run(self) -> Result<()> {
        let (target, app, change, explicit_csreq) = match &self.command {
            Command::Allow(target) => {
                let (app, csreq, explicit) = resolve_change(target)?;
                (&target.target, app, Change::Allow(csreq), explicit)
            }
            Command::Deny(target) => {
                let (app, csreq, explicit) = resolve_change(target)?;
                (&target.target, app, Change::Deny(csreq), explicit)
            }
            Command::Reset(target) => {
                let app = csreq::bundle_id(&target.app)?;
                (target, app, Change::Reset, false)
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
            let note = match (&change, explicit_csreq) {
                (Change::Allow(bytes) | Change::Deny(bytes), true) => {
                    format!(", csreq via --csreq ({} bytes)", bytes.len())
                }
                _ => String::new(),
            };
            println!(
                "Dry run: {action} {service} {app} ({scope}, {}{note})",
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

    #[test]
    fn csreq_hex_decodes_bytes() {
        assert_eq!(
            csreq_hex("fade0c02").unwrap(),
            SerializedCsreq(vec![0xfa, 0xde, 0x0c, 0x02])
        );
        assert_eq!(csreq_hex("FF").unwrap(), SerializedCsreq(vec![0xff]));
        for invalid in ["", "abc", "zz", "fa de", "0x12"] {
            assert!(csreq_hex(invalid).is_err());
        }
    }

    #[test]
    fn csreq_flag_takes_hex_and_is_limited_to_changes() {
        for command in ["allow", "deny"] {
            let args = [
                "tccctl",
                command,
                "camera",
                "org.example.App",
                "--csreq",
                "fade0c02",
            ];
            let cli = Cli::try_parse_from(args).unwrap();
            match cli.command {
                Command::Allow(target) | Command::Deny(target) => {
                    assert_eq!(
                        target.csreq,
                        Some(SerializedCsreq(vec![0xfa, 0xde, 0x0c, 0x02]))
                    );
                }
                _ => panic!("expected a change command"),
            }
            for invalid in ["", "abc", "zz", "fa de"] {
                let args = [
                    "tccctl",
                    command,
                    "camera",
                    "org.example.App",
                    "--csreq",
                    invalid,
                ];
                assert!(Cli::try_parse_from(args).is_err());
            }
        }
        assert!(
            Cli::try_parse_from([
                "tccctl",
                "reset",
                "camera",
                "org.example.App",
                "--csreq",
                "fade0c02"
            ])
            .is_err()
        );
    }

    #[test]
    fn explicit_csreq_skips_lookup_and_requires_a_bundle_id() {
        let target = |app_value: &str, hex: Option<&str>| ChangeTarget {
            target: Target {
                perm: service::resolve("camera").unwrap(),
                app: app(app_value).unwrap(),
                dry_run: false,
            },
            csreq: hex.map(|h| csreq_hex(h).unwrap()),
        };
        let (id, bytes, explicit) =
            resolve_change(&target("org.example.App", Some("fade0c02"))).unwrap();
        assert_eq!(id, "org.example.App");
        assert_eq!(bytes, vec![0xfa, 0xde, 0x0c, 0x02]);
        assert!(explicit);
        assert!(resolve_change(&target("/Applications/App.app", Some("fade0c02"))).is_err());
    }
}
