//! Cache/lock paths and target-directory test fixtures.
//!
//! - Auto-saved results and multi-process exchange files go under the cargo
//!   target directory (`<target>/zenbench/`), next to the benchmark binary,
//!   so `cargo clean` removes them with everything else the build produced.
//! - Cross-process locks go in a per-user cache directory, so every zenbench
//!   process of a user meets on one path whatever its `TMPDIR` says.
//!
//! Neither uses the system temp directory unless no home directory is known.

#[cfg(any(not(target_arch = "wasm32"), test))]
use std::path::Path;
use std::path::PathBuf;

/// Per-user cache directory: tries `$LOCALAPPDATA\zenbench` (Windows),
/// `$XDG_CACHE_HOME/zenbench`, and `$HOME/.cache/zenbench` in order, falling
/// back to a user-scoped `<temp>/zenbench-<user>` directory if home/cache paths
/// are unset or unwritable (for example inside non-root containers with a
/// read-only `/` home directory).
///
/// Private cache directories are created with mode `0700` on Unix and checked
/// not to be symlinks before use.
pub(crate) fn user_cache_dir() -> PathBuf {
    let mut candidates = Vec::new();
    #[cfg(windows)]
    if let Some(dir) = absolute_env("LOCALAPPDATA") {
        candidates.push(dir.join("zenbench"));
    }
    if let Some(dir) = absolute_env("XDG_CACHE_HOME") {
        candidates.push(dir.join("zenbench"));
    }
    if let Some(home) = absolute_env("HOME") {
        candidates.push(home.join(".cache").join("zenbench"));
    }
    let fallback = std::env::temp_dir().join(format!("zenbench-{}", private_user_tag()));
    candidates.push(fallback.clone());

    #[cfg(not(target_arch = "wasm32"))]
    for candidate in &candidates {
        if ensure_writable_private_dir(candidate) {
            return candidate.clone();
        }
    }
    candidates.into_iter().next().unwrap_or(fallback)
}

fn private_user_tag() -> String {
    #[cfg(target_os = "linux")]
    if let Some(uid) = linux_real_uid() {
        return format!("u{uid}");
    }
    for key in ["USER", "LOGNAME", "USERNAME"] {
        if let Some(val) = std::env::var_os(key) {
            let clean: String = val
                .to_string_lossy()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(32)
                .collect();
            if !clean.is_empty() {
                return clean;
            }
        }
    }
    format!("p{}", std::process::id())
}

#[cfg(target_os = "linux")]
fn linux_real_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("Uid:"))?;
    line.split_whitespace().next()?.parse().ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn ensure_writable_private_dir(path: &Path) -> bool {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return false;
        }
    } else {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if builder.create(path).is_err() {
            return false;
        }
    }
    // Verify the directory is actually writable (catches read-only bind mounts,
    // container rootfs `--read-only`, and unwritable pre-existing directories).
    let probe = path.join(format!(
        ".zb-probe-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos())
    ));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// `<target>/zenbench` for the running benchmark binary: `$CARGO_TARGET_DIR`
/// when it is absolute, else the nearest ancestor of the executable holding
/// cargo's `CACHEDIR.TAG` (cargo writes one at the root of every target
/// directory). Falls back to `<user cache>/results` for a binary that does
/// not live under a cargo target directory.
#[cfg(test)]
pub(crate) fn target_zenbench_dir() -> PathBuf {
    if let Some(dir) = absolute_env("CARGO_TARGET_DIR") {
        return dir.join("zenbench");
    }
    if let Some(target) = std::env::current_exe()
        .ok()
        .and_then(|exe| cargo_target_of(&exe))
    {
        return target.join("zenbench");
    }
    user_cache_dir().join("results")
}

/// The cargo target directory containing `path`, found by its `CACHEDIR.TAG`.
#[cfg(test)]
fn cargo_target_of(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|dir| dir.join("CACHEDIR.TAG").is_file())
        .map(Path::to_path_buf)
}

fn absolute_env(key: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(key)?);
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_target_dir_by_its_cachedir_tag() {
        // Fixture beside the test binary (inside target/), not in the temp dir.
        let exe_dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let root = exe_dir.join(format!("zenbench-paths-{}", std::process::id()));
        let deps = root.join("target").join("release").join("deps");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(
            root.join("target").join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        let enclosing = cargo_target_of(&root).expect("test binary runs under a cargo target dir");
        let exe = deps.join("bench-0123abcd");
        // The nearest CACHEDIR.TAG wins…
        assert_eq!(cargo_target_of(&exe), Some(root.join("target")));
        // …and a path outside the fixture target falls through to the enclosing one.
        assert_eq!(
            cargo_target_of(&root.join("elsewhere").join("bin")),
            Some(enclosing)
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn this_test_binary_lives_in_a_cargo_target_dir() {
        // cargo runs unit tests from <target>/<profile>/deps/, so the
        // CACHEDIR.TAG walk must find a target dir for the test binary itself.
        let exe = std::env::current_exe().unwrap();
        assert!(
            cargo_target_of(&exe).is_some(),
            "no CACHEDIR.TAG above {}",
            exe.display()
        );
    }
}
