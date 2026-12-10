//! `--target <spec>`: the grammar `dismpro-cli` and `dismpro.exe` share (TD-0002 §5.1, TD-0009
//! A5.5), and on Windows the spec resolved to the paths a job needs.

use std::{fmt, path::PathBuf};

/// A parsed `--target`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSpec {
    Online,
    /// A volume root or offline Windows root (`D:`, `D:\`, `E:\mnt`).
    Root(PathBuf),
    /// A mounted image directory.
    Image(PathBuf),
}

/// A spec that matches none of the forms. Its text is the CLI's usage message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecError(pub String);

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid --target {:?} (use online, D:, a path like D:\\ or image:<dir>)",
            self.0
        )
    }
}

impl std::error::Error for SpecError {}

/// Parses `online`, a drive (`D:` means its root), a path that starts with a drive, or
/// `image:<dir>`.
///
/// # Errors
/// [`SpecError`] for anything else.
pub fn parse(s: &str) -> Result<TargetSpec, SpecError> {
    if s.eq_ignore_ascii_case("online") {
        return Ok(TargetSpec::Online);
    }
    if let Some(dir) = s.strip_prefix("image:") {
        return Ok(TargetSpec::Image(PathBuf::from(dir)));
    }
    let bytes = s.as_bytes();
    let is_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if is_drive {
        // `D:` alone means the volume root, not the current directory on D:.
        let root = if s.len() == 2 {
            format!("{s}\\")
        } else {
            s.to_owned()
        };
        return Ok(TargetSpec::Root(PathBuf::from(root)));
    }
    Err(SpecError(s.to_owned()))
}

#[cfg(windows)]
pub use resolved::{ResolveError, Resolved};

#[cfg(windows)]
mod resolved {
    use std::path::{Path, PathBuf};

    use dpro_core::{id::TargetId, plan::OsBuild};
    use dpro_win::{
        dism::{DismApi, Session},
        system,
    };

    use super::TargetSpec;
    use crate::{
        identity::Facts,
        registry::{OfflineRegistry, OnlineRegistry},
    };

    /// A `--target` resolved to concrete paths.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Resolved {
        /// Where the journal lives (`<volume>\ProgramData\DismPro`).
        pub volume_root: PathBuf,
        /// The image root DISM opens (`DISM_ONLINE_IMAGE` for the running OS).
        pub image_root: Option<PathBuf>,
        pub windows_dir: PathBuf,
    }

    /// Why a spec doesn't resolve.
    #[derive(Debug, thiserror::Error)]
    pub enum ResolveError {
        #[error(transparent)]
        Os(#[from] dpro_win::Error),
        #[error("no Windows installation at {}", .0.display())]
        NotWindows(PathBuf),
    }

    impl Resolved {
        /// Resolves `spec`. An offline root must hold `Windows\System32\config\SYSTEM`.
        ///
        /// # Errors
        /// [`ResolveError::Os`] if the running Windows' folder can't be read,
        /// [`ResolveError::NotWindows`] for a root without Windows.
        pub fn new(spec: &TargetSpec) -> Result<Self, ResolveError> {
            Ok(match spec {
                TargetSpec::Online => {
                    let windows_dir = system::windows_directory()?;
                    let volume_root = windows_dir
                        .parent()
                        .map_or_else(|| PathBuf::from("C:\\"), Path::to_path_buf);
                    Self {
                        volume_root,
                        image_root: None,
                        windows_dir,
                    }
                }
                TargetSpec::Root(root) | TargetSpec::Image(root) => {
                    let windows_dir = root.join("Windows");
                    let system_hive = windows_dir.join("System32").join("config").join("SYSTEM");
                    if system::probe(&system_hive).is_none() {
                        return Err(ResolveError::NotWindows(root.clone()));
                    }
                    Self {
                        volume_root: root.clone(),
                        image_root: Some(root.clone()),
                        windows_dir,
                    }
                }
            })
        }

        /// `(TargetId, OsBuild)`; zeros when the registry can't be read (CAVEATS.md §9).
        #[must_use]
        pub fn identity(&self) -> (TargetId, OsBuild) {
            let facts = self.facts();
            (facts.target_id, facts.os_build)
        }

        /// Identity and edition from one read of the registry. Read it before DISM opens an
        /// offline image: its hives can't be loaded twice.
        #[must_use]
        pub fn facts(&self) -> Facts {
            let facts = match &self.image_root {
                None => OnlineRegistry::open().ok().map(|r| Facts::read(&r)),
                Some(_) => OfflineRegistry::load(&self.windows_dir)
                    .ok()
                    .map(|r| Facts::read(&r)),
            };
            facts.unwrap_or(Facts::UNKNOWN)
        }

        /// Opens a DISM session on the target.
        ///
        /// # Errors
        /// DISM's error when the image can't be opened.
        pub fn open<'api>(&self, api: &'api DismApi) -> dpro_win::error::Result<Session<'api>> {
            match &self.image_root {
                None => Session::open_online(api),
                Some(root) => Session::open_offline(api, root, None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_form() {
        assert_eq!(parse("online"), Ok(TargetSpec::Online));
        assert_eq!(parse("ONLINE"), Ok(TargetSpec::Online));
        assert_eq!(parse("D:"), Ok(TargetSpec::Root(PathBuf::from("D:\\"))));
        assert_eq!(
            parse("E:\\mnt"),
            Ok(TargetSpec::Root(PathBuf::from("E:\\mnt")))
        );
        assert_eq!(
            parse("image:C:\\mnt"),
            Ok(TargetSpec::Image(PathBuf::from("C:\\mnt")))
        );
    }

    #[test]
    fn refuses_the_rest_with_the_usage_text() {
        let e = parse("somewhere").unwrap_err();
        assert!(e.to_string().contains("use online, D:"), "{e}");
        assert!(parse("").is_err());
        assert!(parse("1:").is_err());
    }
}
