//! Reject incompatible presentation options before opening a host or DRM card.
use std::ffi::{OsStr, OsString};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Selection {
    Gles,
    Blit,
    Sampled,
    Native,
}

impl Selection {
    pub(crate) fn current() -> Result<Self, &'static str> {
        Self::parse(
            std::env::args_os().skip(1),
            cfg!(feature = "vulkan"),
            std::env::var_os("STRATA_PROFILE_KMS_GLES").as_deref() == Some(OsStr::new("1")),
        )
    }

    fn parse(
        args: impl IntoIterator<Item = OsString>,
        built: bool,
        force_gles: bool,
    ) -> Result<Self, &'static str> {
        let mut choice = Self::Gles;
        let mut native = false;
        for arg in args {
            let requested = match arg.to_str() {
                Some("--kms") => {
                    native = true;
                    continue;
                }
                Some("--vulkan-present") => Self::Blit,
                Some("--vulkan-sampled-present") => Self::Sampled,
                Some("--vulkan-kms-present") => Self::Native,
                _ => continue,
            };
            if choice != Self::Gles && choice != requested {
                return Err("choose only one Vulkan presentation method");
            }
            choice = requested;
        }
        if choice != Self::Gles && !built {
            return Err("Vulkan presentation requires building with --features vulkan");
        }
        match choice {
            Self::Native if !native => Err("--vulkan-kms-present requires --kms CARD CONNECTOR"),
            Self::Native if force_gles => {
                Err("cannot request both Vulkan KMS and forced GLES transfer")
            }
            Self::Blit | Self::Sampled if native => Err(
                "Vulkan WSI requires a nested Wayland session; use --vulkan-kms-present for KMS",
            ),
            _ => Ok(choice),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(line: &str) -> impl Iterator<Item = OsString> + '_ {
        line.split_whitespace().map(OsString::from)
    }

    #[test]
    fn implicit_backend_is_always_gles() {
        for line in ["", "--kms card primary --mirror secondary", "--overview"] {
            for built in [false, true] {
                assert_eq!(
                    Selection::parse(args(line), built, false),
                    Ok(Selection::Gles)
                );
            }
        }
    }

    #[test]
    fn explicit_requests_require_the_feature_and_their_own_host() {
        for (line, choice) in [
            ("--vulkan-present", Selection::Blit),
            ("--vulkan-sampled-present", Selection::Sampled),
            ("--kms card primary --vulkan-kms-present", Selection::Native),
        ] {
            assert_eq!(Selection::parse(args(line), true, false), Ok(choice));
            assert!(Selection::parse(args(line), false, false).is_err());
        }
        for line in [
            "--vulkan-kms-present",
            "--kms card primary --vulkan-present",
            "--vulkan-sampled-present --kms card primary",
            "--vulkan-sampled-present --vulkan-present",
            "--vulkan-kms-present --vulkan-present --kms card primary",
            "--vulkan-kms-present --kms card primary --vulkan-sampled-present",
        ] {
            assert!(Selection::parse(args(line), true, false).is_err(), "{line}");
        }
        assert!(
            Selection::parse(args("--kms card primary --vulkan-kms-present"), true, true).is_err()
        );
    }
}
