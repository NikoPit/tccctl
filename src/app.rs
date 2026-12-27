//! Resolve app bundles without launching them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};

/// Return only the specified bundle, or all installed copies with this identifier.
pub fn resolve(app: &str, path: Option<&Path>) -> Result<Vec<PathBuf>> {
    ensure!(
        objc2::available!(macos = 12.0),
        "app lookup requires macOS 12 or newer"
    );
    autoreleasepool(|_| {
        let identifier = NSString::from_str(app);
        if let Some(path) = path {
            verify_path(path, &identifier)
                .with_context(|| format!("cannot verify {app} at {}", path.display()))?;
            return Ok(vec![path.to_owned()]);
        }

        NSWorkspace::sharedWorkspace()
            .URLsForApplicationsWithBundleIdentifier(&identifier)
            .iter()
            .map(|url| {
                verify_identifier(&url, &identifier)
                    .with_context(|| format!("cannot verify {app} at {url:?}"))?;
                url.to_file_path()
                    .with_context(|| format!("invalid app bundle URL: {url:?}"))
            })
            .collect()
    })
}

fn verify_path(path: &Path, identifier: &NSString) -> Result<()> {
    let metadata = path.metadata().context("cannot access the app bundle")?;
    ensure!(
        metadata.is_dir()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app")),
        "expected a .app bundle directory"
    );
    let url = NSURL::from_directory_path(path).context("invalid app bundle path")?;
    verify_identifier(&url, identifier)
}

fn verify_identifier(url: &NSURL, identifier: &NSString) -> Result<()> {
    let bundle = NSBundle::bundleWithURL(url).context("cannot read the app bundle")?;
    let actual = bundle
        .bundleIdentifier()
        .context("cannot read CFBundleIdentifier from the app bundle")?;
    ensure!(
        &*actual == identifier,
        "bundle identifier does not match (found {actual})"
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_path_error(path: &Path, expected: &str) {
        let error = resolve("org.example.App", Some(path)).unwrap_err();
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
        assert_path_error(&path, "expected a .app bundle directory");
        assert_path_error(dir.path(), "expected a .app bundle directory");
        let empty = dir.path().join("Empty.app");
        std::fs::create_dir(&empty).unwrap();
        assert_path_error(&empty, "cannot read");
    }

    #[test]
    fn resolves_only_the_requested_bundle_and_checks_its_identifier() {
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

        let error = resolve("org.example.Other", Some(&path)).unwrap_err();
        assert!(format!("{error:#}").contains("bundle identifier does not match"));
        assert_eq!(resolve("org.example.App", Some(&path)).unwrap(), [path]);
    }
}
