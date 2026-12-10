//! Process invocation read once at the process boundary.
//!
//! [`Args`] owns the raw argument vector; every module below `main` receives a
//! typed option value or a `&Args` borrowed from this single read. Nothing outside
//! this module calls `std::env::args`, so the worker thread, render modules and
//! lab/replay drivers can no longer observe a different command line from the one
//! `main` saw.
//!
//! The lookup semantics deliberately match the previous `std::env::args()`
//! predicates: `has` matches any token including option values, and `value` keeps
//! the **first** occurrence of a flag. Repeated flags are therefore not merged or
//! reordered; the last occurrence only wins where a parser explicitly loops.
//!
//! See `docs/05-rendering-app.md` §1.

use std::path::PathBuf;

/// Raw process arguments (without the executable name).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    values: Vec<String>,
}

impl Args {
    /// Read the process arguments exactly once.
    pub fn from_env() -> Self {
        Self::from_values(std::env::args().skip(1))
    }

    /// Build from arbitrary tokens. Used by the default constructors and tests.
    pub fn from_values(values: impl IntoIterator<Item = String>) -> Self {
        Self {
            values: values.into_iter().collect(),
        }
    }

    /// True when `flag` occurs anywhere, including as another flag's value.
    pub fn has(&self, flag: &str) -> bool {
        self.values.iter().any(|argument| argument == flag)
    }

    /// Value following the first occurrence of `name`, if one exists.
    ///
    /// A trailing flag with no following token returns `None`, matching
    /// `skip_while(..).nth(1)`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .position(|argument| argument == name)
            .and_then(|index| self.values.get(index + 1))
            .map(String::as_str)
    }

    /// The raw token vector, for manifests and diagnostics.
    pub fn raw(&self) -> &[String] {
        &self.values
    }

    /// Parse `--viewport WIDTHxHEIGHT` into physical pixels.
    ///
    /// Both dimensions must be positive; a malformed value panics at startup
    /// rather than producing a silently different capture size.
    pub fn viewport(&self) -> Option<[u32; 2]> {
        self.value("--viewport").map(|size| {
            let (width, height) = size
                .split_once('x')
                .expect("--viewport expects WIDTHxHEIGHT");
            let dimensions: [u32; 2] = [
                width.parse().expect("viewport width"),
                height.parse().expect("viewport height"),
            ];
            assert!(dimensions.iter().all(|&n| n > 0));
            dimensions
        })
    }
}

/// Capture driver options: where to write, which site to frame and whether to audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureOptions {
    pub directory: PathBuf,
    pub site: Option<String>,
    pub audit: bool,
}

impl CaptureOptions {
    /// Returns `None` when `--capture` is absent. A trailing `--capture` without a
    /// directory also returns `None`, preserving the old driver-selection order.
    pub fn parse(args: &Args) -> Option<Self> {
        Some(Self {
            directory: PathBuf::from(args.value("--capture")?),
            site: args.value("--site").map(str::to_owned),
            audit: args.has("--audit"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(tokens: &[&str]) -> Args {
        Args::from_values(tokens.iter().map(|token| (*token).to_owned()))
    }

    #[test]
    fn empty_invocation_has_no_flags_or_values() {
        let args = Args::default();
        assert!(!args.has("--lab"));
        assert_eq!(args.value("--lab"), None);
        assert_eq!(args.raw(), &[] as &[String]);
        assert_eq!(args.viewport(), None);
    }

    #[test]
    fn repeated_value_flags_keep_the_first_occurrence() {
        let args = args(&["--seed", "1", "--seed", "2"]);
        assert_eq!(args.value("--seed"), Some("1"));
        assert!(args.has("--seed"));
    }

    #[test]
    fn a_trailing_flag_has_no_value() {
        let args = args(&["--capture"]);
        assert!(args.has("--capture"));
        assert_eq!(args.value("--capture"), None);
        assert_eq!(CaptureOptions::parse(&args), None);
    }

    #[test]
    fn boolean_flags_match_even_when_they_are_values() {
        // The previous predicates scanned every token, including option values.
        let args = args(&["--site", "--audit"]);
        assert!(args.has("--audit"));
        assert_eq!(args.value("--site"), Some("--audit"));
    }

    #[test]
    fn viewport_parses_and_rejects_non_positive_sizes() {
        assert_eq!(
            args(&["--viewport", "1280x720"]).viewport(),
            Some([1280, 720])
        );
        assert!(std::panic::catch_unwind(|| args(&["--viewport", "0x720"]).viewport()).is_err());
        assert!(std::panic::catch_unwind(|| args(&["--viewport", "wide"]).viewport()).is_err());
    }

    #[test]
    fn capture_options_carry_directory_site_and_audit() {
        let options = CaptureOptions::parse(&args(&[
            "--capture",
            "build/capture",
            "--site",
            "valley",
            "--audit",
        ]))
        .expect("capture options");
        assert_eq!(options.directory, PathBuf::from("build/capture"));
        assert_eq!(options.site.as_deref(), Some("valley"));
        assert!(options.audit);
    }

    #[test]
    fn raw_tokens_preserve_order_for_the_lab_manifest() {
        let args = args(&["--lab", "out", "--fixture", "valley-ground"]);
        assert_eq!(
            args.raw(),
            &[
                "--lab".to_owned(),
                "out".to_owned(),
                "--fixture".to_owned(),
                "valley-ground".to_owned()
            ]
        );
    }
}
