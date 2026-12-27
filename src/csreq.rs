//! Read and verify an app's code signing requirement for the TCC `csreq` column.

use std::{
    path::Path,
    ptr::{self, NonNull},
};

use anyhow::{Context, Result, bail, ensure};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::{CFRetained, Type};
use objc2_foundation::{NSBundle, NSString, NSURL};
use objc2_security::{
    SecCSFlags, SecCode, SecCopyErrorMessageString, SecStaticCode, errSecSuccess,
};

/// Verify the specified bundle or resolve installed copies without launching them.
/// Reject conflicting signing identities regardless of Launch Services' ordering.
pub fn for_app(app: &str, path: Option<&Path>) -> Result<Vec<u8>> {
    ensure!(
        objc2::available!(macos = 12.0),
        "app lookup requires macOS 12 or newer"
    );
    autoreleasepool(|_| {
        let identifier = NSString::from_str(app);
        if let Some(path) = path {
            return for_app_path(path, &identifier)
                .with_context(|| format!("cannot verify {app} at {}", path.display()));
        }
        let urls =
            NSWorkspace::sharedWorkspace().URLsForApplicationsWithBundleIdentifier(&identifier);
        let requirements = urls.iter().map(|url| {
            read(&url, &identifier).with_context(|| format!("cannot verify {app} at {url:?}"))
        });
        unique(app, requirements)
    })
}

fn for_app_path(path: &Path, identifier: &NSString) -> Result<Vec<u8>> {
    let metadata = path.metadata().context("cannot access the app bundle")?;
    ensure!(
        metadata.is_dir()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app")),
        "expected a .app bundle directory"
    );
    let url = NSURL::from_directory_path(path).context("invalid app bundle path")?;
    read(&url, identifier)
}

fn unique(app: &str, mut requirements: impl Iterator<Item = Result<Vec<u8>>>) -> Result<Vec<u8>> {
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

fn read(url: &NSURL, identifier: &NSString) -> Result<Vec<u8>> {
    let bundle = NSBundle::bundleWithURL(url).context("cannot read the app bundle")?;
    let actual = bundle
        .bundleIdentifier()
        .context("cannot read CFBundleIdentifier from the app bundle")?;
    ensure!(
        &*actual == identifier,
        "bundle identifier does not match (found {actual})"
    );

    signing_requirement(url).context("cannot verify the app's code signature")
}

fn signing_requirement(url: &NSURL) -> Result<Vec<u8>> {
    let flags = SecCSFlags::DefaultFlags;
    let mut code = ptr::null();
    let mut requirement = ptr::null_mut();
    let mut data = ptr::null();

    // SAFETY: Each out parameter points to a live local. The Create and Copy
    // calls transfer one reference on success, which we immediately adopt.
    unsafe {
        check(SecStaticCode::create_with_path(
            url.as_ref(),
            flags,
            NonNull::from(&mut code),
        ))?;
        let code = owned(code)?;
        check(SecCode::copy_designated_requirement(
            &code,
            flags,
            NonNull::from(&mut requirement),
        ))?;
        let requirement = owned(requirement)?;
        // Copying the designated requirement alone does not validate the signature.
        check(code.check_validity(SecCSFlags::NoNetworkAccess, Some(&requirement)))?;
        check(requirement.copy_data(flags, NonNull::from(&mut data)))?;
        Ok(owned(data)?.to_vec())
    }
}

/// The pointer must be null or a retained object returned under the Create rule.
unsafe fn owned<T: Type>(ptr: *const T) -> Result<CFRetained<T>> {
    let ptr = NonNull::new(ptr.cast_mut()).context("Security returned no object")?;
    // SAFETY: The caller transfers ownership of one reference.
    Ok(unsafe { CFRetained::from_raw(ptr) })
}

fn check(status: i32) -> Result<()> {
    if status == errSecSuccess {
        return Ok(());
    }
    // SAFETY: The reserved argument must be null.
    if let Some(message) = unsafe { SecCopyErrorMessageString(status, ptr::null_mut()) } {
        bail!("{message} (OSStatus {status})");
    }
    bail!("Security returned OSStatus {status}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_requires_a_consistent_signing_identity() {
        let app = "org.example.App";
        assert!(unique(app, std::iter::empty()).is_err());
        assert_eq!(
            unique(app, [Ok(vec![1]), Ok(vec![1])].into_iter()).unwrap(),
            vec![1]
        );
        assert!(unique(app, [Ok(vec![1]), Ok(vec![2])].into_iter()).is_err());
        assert!(
            unique(
                app,
                [Ok(vec![1]), Err(anyhow::anyhow!("invalid signature"))].into_iter()
            )
            .is_err()
        );
    }

    fn assert_path_error(path: &Path, expected: &str) {
        let error = for_app("org.example.App", Some(path)).unwrap_err();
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
    fn checks_bundle_id_before_verifying_the_signature() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Unsigned App.app");
        let contents = path.join("Contents");
        let executable = contents.join("MacOS/Example");
        std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            r#"<?xml version="1.0"?>
            <plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>org.example.App</string>
                <key>CFBundleExecutable</key><string>Example</string>
                <key>CFBundlePackageType</key><string>APPL</string>
            </dict></plist>"#,
        )
        .unwrap();
        std::fs::write(executable, "#!/bin/sh\nexit 0\n").unwrap();

        let error = for_app("org.example.Other", Some(&path)).unwrap_err();
        assert!(format!("{error:#}").contains("bundle identifier does not match"));
        assert_path_error(&path, "cannot verify the app's code signature");
    }

    #[test]
    fn rejects_an_unreadable_app_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let url = NSURL::from_directory_path(dir.path()).unwrap();
        assert!(read(&url, &NSString::from_str("org.example.App")).is_err());
    }
}
