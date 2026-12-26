use std::{fmt, path::PathBuf};

use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    User,
    System,
}

impl Scope {
    pub fn path(self) -> Result<PathBuf> {
        let root = match self {
            Self::User => std::env::home_dir().context("could not determine the home directory")?,
            Self::System => PathBuf::from("/"),
        };
        ensure!(root.is_absolute(), "expected an absolute home directory");
        Ok(root.join("Library/Application Support/com.apple.TCC/TCC.db"))
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::User => "user",
            Self::System => "system",
        })
    }
}

// Only route services with a known database and a single app as the subject.
const PERMISSIONS: &[(&str, &str, Scope)] = &[
    ("camera", "kTCCServiceCamera", Scope::User),
    ("microphone", "kTCCServiceMicrophone", Scope::User),
    ("contacts", "kTCCServiceAddressBook", Scope::User),
    ("calendar", "kTCCServiceCalendar", Scope::User),
    ("reminders", "kTCCServiceReminders", Scope::User),
    ("photos", "kTCCServicePhotos", Scope::User),
    ("photos-add", "kTCCServicePhotosAdd", Scope::User),
    (
        "desktop-folder",
        "kTCCServiceSystemPolicyDesktopFolder",
        Scope::User,
    ),
    (
        "documents-folder",
        "kTCCServiceSystemPolicyDocumentsFolder",
        Scope::User,
    ),
    (
        "downloads-folder",
        "kTCCServiceSystemPolicyDownloadsFolder",
        Scope::User,
    ),
    (
        "network-volumes",
        "kTCCServiceSystemPolicyNetworkVolumes",
        Scope::User,
    ),
    (
        "removable-volumes",
        "kTCCServiceSystemPolicyRemovableVolumes",
        Scope::User,
    ),
    ("accessibility", "kTCCServiceAccessibility", Scope::System),
    (
        "full-disk-access",
        "kTCCServiceSystemPolicyAllFiles",
        Scope::System,
    ),
    ("screen-capture", "kTCCServiceScreenCapture", Scope::System),
    ("input-monitoring", "kTCCServiceListenEvent", Scope::System),
];

pub fn help() -> String {
    let mut text = String::from("Permissions by database:");
    for scope in [Scope::User, Scope::System] {
        let names: Vec<_> = PERMISSIONS
            .iter()
            .filter(|(_, _, db)| *db == scope)
            .map(|(name, _, _)| *name)
            .collect();
        text.push_str(&format!("\n  {scope}: {}", names.join(", ")));
    }
    text.push_str("\nThe permission determines which database is updated.");
    text
}

pub fn resolve(permission: &str) -> Result<(&'static str, Scope), String> {
    PERMISSIONS
        .iter()
        .find(|&&(name, service, _)| permission == name || permission == service)
        .map(|&(_, service, scope)| (service, scope))
        .ok_or_else(|| match permission {
            "kTCCServiceAll" => "specify one service at a time".into(),
            "kTCCServiceAppleEvents" => {
                "Apple Events requires a target application and is unsupported".into()
            }
            _ => "unsupported permission, see tccctl --help".into(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_full_identifiers_route_consistently() {
        for &(name, service, scope) in PERMISSIONS {
            for value in [name, service] {
                assert_eq!(resolve(value).unwrap(), (service, scope));
            }
        }
        assert_eq!(resolve("camera").unwrap().1, Scope::User);
        assert_eq!(resolve("accessibility").unwrap().1, Scope::System);
    }

    #[test]
    fn reject_permissions_without_a_known_database() {
        for invalid in [
            "camrea",
            "kTCCService",
            "kTCCServiceExample",
            "kTCCServiceBad Name",
            "kTCCServiceAppleEvents",
            "kTCCServiceAll",
        ] {
            assert!(resolve(invalid).is_err());
        }
    }
}
