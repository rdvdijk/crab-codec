//! Where tests find and leave their files.

use std::path::{Path, PathBuf};
use std::{env, fs};

/// The folder with everything that the tests need, if they do not run where they were built. See
/// `tools/windows/test.sh`.
pub fn moved_to() -> Option<PathBuf> {
    env::var_os("CRAB_TEST_FOLDER").map(PathBuf::from)
}

/// The folder with example files.
pub fn testdata() -> PathBuf {
    moved_to().map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata"),
        |folder| folder.join("testdata"),
    )
}

/// An empty folder. `parent` is the `CARGO_TARGET_TMPDIR` of the test, which only Cargo knows.
pub fn temporary_folder(parent: &str, name: &str) -> PathBuf {
    let folder = moved_to().unwrap_or_else(|| parent.into()).join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}
