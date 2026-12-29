//! Resolve app bundles and verify their signing requirements without launching them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};

use crate::csreq;

#[derive(Clone, Debug)]
pub enum App {
    BundleId(BundleId),
    Path(PathBuf),
}

impl std::str::FromStr for App {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.contains('/') {
            Ok(Self::Path(value.into()))
        } else {
            value.parse().map(Self::BundleId)
        }
    }
}

#[derive(Clone, Debug)]
pub struct BundleId(pub String);

impl std::str::FromStr for BundleId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.split('.').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            Ok(Self(value.to_owned()))
        } else {
            Err("expected a bundle identifier such as org.example.App".into())
        }
    }
}

impl App {
    /// Return the bundle ID and verified signing requirement for the TCC record.
    pub fn verify(self) -> Result<(BundleId, Vec<u8>)> {
        ensure!(
            objc2::available!(macos = 12.0),
            "app lookup requires macOS 12 or newer"
        );
        match self {
            Self::Path(path) => {
                let id = autoreleasepool(|_| identifier_at(&path))
                    .with_context(|| format!("cannot identify app at {}", path.display()))?;
                Ok((id, csreq::for_app(&path)?))
            }
            Self::BundleId(id) => {
                let paths = installed_paths(&id.0)?;
                let requirement =
                    unique_requirement(&id.0, paths.iter().map(|path| csreq::for_app(path)))?;
                Ok((id, requirement))
            }
        }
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

fn installed_paths(app: &str) -> Result<Vec<PathBuf>> {
    autoreleasepool(|_| {
        let identifier = NSString::from_str(app);
        NSWorkspace::sharedWorkspace()
            .URLsForApplicationsWithBundleIdentifier(&identifier)
            .iter()
            .map(|url| {
                let actual = read_identifier(&url)
                    .with_context(|| format!("cannot verify {app} at {url:?}"))?;
                ensure!(
                    actual.0 == app,
                    "expected {app} at {url:?}, found {}",
                    actual.0
                );
                url.to_file_path()
                    .with_context(|| format!("invalid app bundle URL: {url:?}"))
            })
            .collect()
    })
}

fn identifier_at(path: &Path) -> Result<BundleId> {
    let metadata = path.metadata().context("cannot access the app bundle")?;
    ensure!(
        metadata.is_dir()
            && path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("app") || ext.eq_ignore_ascii_case("xpc")
            }),
        "expected a .app or .xpc bundle directory"
    );
    let url = NSURL::from_directory_path(path).context("invalid app bundle path")?;
    read_identifier(&url)
}

fn read_identifier(url: &NSURL) -> Result<BundleId> {
    let bundle = NSBundle::bundleWithURL(url).context("cannot read the app bundle")?;
    let actual = bundle
        .bundleIdentifier()
        .context("cannot read CFBundleIdentifier from the app bundle")?;
    actual.to_string().parse().map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn assert_path_error(path: &Path, expected: &str) {
        let error = App::Path(path.to_owned()).verify().unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains(expected), "{message}");
    }

    #[test]
    fn rejects_missing_paths_and_non_bundles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Missing.app");
        assert_path_error(&path, "cannot access the app bundle");
        std::fs::write(&path, "").unwrap();
        assert_path_error(&path, "expected a .app or .xpc bundle directory");
        assert_path_error(dir.path(), "expected a .app or .xpc bundle directory");
        let empty = dir.path().join("Empty.app");
        std::fs::create_dir(&empty).unwrap();
        assert_path_error(&empty, "cannot read");
    }

    #[test]
    fn rejects_invalid_embedded_identifiers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Invalid.app");
        let contents = path.join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            r#"<plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>org..App</string>
            </dict></plist>"#,
        )
        .unwrap();
        assert_path_error(&path, "expected a bundle identifier");
    }

    #[test]
    fn reads_the_embedded_identifier_before_checking_the_signature() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Example App.app");
        let contents = path.join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            r#"<plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>org.example.App</string>
            </dict></plist>"#,
        )
        .unwrap();

        assert_eq!(identifier_at(&path).unwrap().0, "org.example.App");
        assert_path_error(&path, "cannot verify code signature");
    }
}
