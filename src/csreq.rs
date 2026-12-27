//! Read and verify an app's code signing requirement for the TCC `csreq` column.

use std::{
    path::Path,
    ptr::{self, NonNull},
};

use anyhow::{Context, Result, bail};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFRetained, Type};
use objc2_foundation::NSURL;
use objc2_security::{
    SecCSFlags, SecCode, SecCopyErrorMessageString, SecStaticCode, errSecSuccess,
};

pub fn for_app(path: &Path) -> Result<Vec<u8>> {
    autoreleasepool(|_| {
        let url = NSURL::from_directory_path(path).context("invalid app bundle path")?;
        signing_requirement(&url)
    })
    .with_context(|| format!("cannot verify code signature at {}", path.display()))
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
    fn rejects_unsigned_bundles() {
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

        let error = for_app(&path).unwrap_err();
        assert!(error.to_string().contains(&path.display().to_string()));
        assert!(format!("{error:#}").contains("OSStatus"));
    }
}
