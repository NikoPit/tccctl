//! Read and verify an app's code signing requirement for the TCC `csreq` column.

use std::{
    path::{Path, PathBuf},
    ptr::{self, NonNull},
};

use anyhow::{Context, Result, bail, ensure};
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::{CFRetained, Type};
use objc2_foundation::{NSBundle, NSString, NSURL};
use objc2_security::{
    SecCSFlags, SecCode, SecCopyErrorMessageString, SecStaticCode, errSecSuccess,
};

/// An app specified by its bundle identifier or its bundle path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum App {
    BundleId(String),
    Path(PathBuf),
}

/// An app whose bundle identifier and signing requirement have been resolved.
pub struct ResolvedApp {
    pub bundle_id: String,
    pub csreq: Vec<u8>,
}

/// Return the bundle identifier used as the TCC client for an app target.
/// Path targets are read from their bundle metadata without verifying a signature.
pub fn bundle_id(app: &App) -> Result<String> {
    match app {
        App::BundleId(identifier) => Ok(identifier.clone()),
        App::Path(path) => autoreleasepool(|_| {
            let url = app_url(path)?;
            let identifier = bundle_identifier(&url)
                .with_context(|| format!("cannot read app bundle at {}", path.display()))?;
            Ok(identifier.to_string())
        }),
    }
}

/// Resolve an app without launching it and verify its signing requirement.
/// Bundle IDs require all installed copies to have the same identity; paths
/// inspect only the specified bundle.
pub fn for_app(app: &App) -> Result<ResolvedApp> {
    ensure!(
        objc2::available!(macos = 12.0),
        "app lookup requires macOS 12 or newer"
    );
    autoreleasepool(|_| match app {
        App::BundleId(app) => {
            let identifier = NSString::from_str(app);
            let urls =
                NSWorkspace::sharedWorkspace().URLsForApplicationsWithBundleIdentifier(&identifier);
            let requirements = urls.iter().map(|url| {
                read(&url, &identifier).with_context(|| format!("cannot verify {app} at {url:?}"))
            });
            Ok(ResolvedApp {
                bundle_id: app.clone(),
                csreq: unique(app, requirements)?,
            })
        }
        App::Path(path) => {
            let url = app_url(path)?;
            let identifier = bundle_identifier(&url)
                .with_context(|| format!("cannot read app bundle at {}", path.display()))?;
            let csreq = read(&url, &identifier)
                .with_context(|| format!("cannot verify {} at {url:?}", path.display()))?;
            Ok(ResolvedApp {
                bundle_id: identifier.to_string(),
                csreq,
            })
        }
    })
}

fn app_url(path: &Path) -> Result<Retained<NSURL>> {
    NSURL::from_directory_path(path).with_context(|| format!("invalid app path {}", path.display()))
}

fn bundle(url: &NSURL) -> Result<Retained<NSBundle>> {
    NSBundle::bundleWithURL(url).context("cannot read the app bundle")
}

fn bundle_identifier(url: &NSURL) -> Result<Retained<NSString>> {
    bundle(url)?
        .bundleIdentifier()
        .context("app bundle has no bundle identifier")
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
    let bundle = bundle(url)?;
    ensure!(
        bundle.bundleIdentifier().as_deref() == Some(identifier),
        "bundle identifier does not match"
    );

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

    #[test]
    fn resolves_bundle_id_from_an_app_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Example.app");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(
            path.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>org.example.App</string>
    <key>CFBundleExecutable</key>
    <string>Example</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
</dict>
</plist>"#,
        )
        .unwrap();

        assert_eq!(
            bundle_id(&App::Path(path)).unwrap(),
            "org.example.App".to_owned()
        );
        assert_eq!(
            bundle_id(&App::BundleId("org.example.Other".into())).unwrap(),
            "org.example.Other".to_owned()
        );
    }

    #[test]
    fn rejects_an_unreadable_app_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let url = NSURL::from_directory_path(dir.path()).unwrap();
        assert!(read(&url, &NSString::from_str("org.example.App")).is_err());
    }
}
