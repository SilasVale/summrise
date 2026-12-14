//! Finding the install root a check stages in: the directory the running app's install owns.

use std::io;
use std::path::{Path, PathBuf};

use super::UpdateError;

/// The install root a [`check_update`] call stages in: the directory the running app's install owns.
///
/// This is the same rule the hidden `--stage` mode uses when `--install` is absent. A flat install
/// starts the app from `<install>/summrise-device.exe`, so the executable's directory is the root.
/// A versioned install starts it from `<install>/versions/<name>/summrise-device.exe`, one level
/// below the root the pointer belongs to; the pointer's presence is what proves the parent is the
/// install and not just a directory that happens to be called `versions`.
pub(crate) fn install_root() -> Result<PathBuf, UpdateError> {
    let exe = std::env::current_exe().map_err(UpdateError::Io)?;
    let dir = exe.parent().ok_or_else(|| {
        UpdateError::Io(io::Error::other(
            "the running executable has no parent directory",
        ))
    })?;
    Ok(install_root_of(dir))
}

/// [`install_root`] for one executable's directory, without reading this process's own path.
pub(crate) fn install_root_of(dir: &Path) -> PathBuf {
    let versioned = dir
        .parent()
        .filter(|versions| versions.file_name().is_some_and(|name| name == "versions"))
        .and_then(Path::parent)
        .filter(|install| install.join(crate::update::CURRENT_POINTER).is_file());
    versioned
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::test_support::TempDir;

    use super::install_root_of;

    #[test]
    fn a_versioned_install_root_is_the_directory_that_holds_the_pointer() {
        let dir = TempDir::new("install-root-versioned");
        let install = dir.join("install");
        let version = install.join("versions").join("2.0.3");
        fs::create_dir_all(&version).expect("the version directory is creatable");
        fs::write(install.join("current.txt"), "2.0.3\n").expect("the pointer is writable");

        assert_eq!(
            install_root_of(&version),
            install,
            "the app lives in versions/<name>/; its install root is where current.txt lives"
        );
    }

    #[test]
    fn a_flat_install_root_is_the_executable_directory() {
        let dir = TempDir::new("install-root-flat");
        let install = dir.join("install");
        fs::create_dir_all(&install).expect("the install directory is creatable");

        assert_eq!(
            install_root_of(&install),
            install,
            "without a pointer the flat directory is the install"
        );
    }

    #[test]
    fn a_versions_directory_without_a_pointer_is_not_an_install_root() {
        let dir = TempDir::new("install-root-no-pointer");
        let version = dir.join("install").join("versions").join("2.0.3");
        fs::create_dir_all(&version).expect("the nested directory is creatable");

        assert_eq!(
            install_root_of(&version),
            version,
            "the name of a parent is not proof; the pointer is"
        );
    }
}
