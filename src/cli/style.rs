//! Minimal ANSI styling for interactive terminal output.
//!
//! Kept strictly in `src/cli/` so the library crate stays free of terminal
//! concerns. Zero external dependencies: plain SGR escape codes only.

use std::ffi::OsStr;
use std::io::IsTerminal;

/// Controls whether CLI text output emits ANSI escape sequences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    color: bool,
}

impl Style {
    pub const PLAIN: Style = Style { color: false };
    #[cfg(test)]
    pub const COLOR: Style = Style { color: true };

    /// Resolve styling for stdout: color only on an interactive TTY when
    /// `NO_COLOR` is unset/empty, `TERM` is not `dumb`, and `SHOGEN_SESSION`
    /// is unset/empty (agent harnesses often run commands in a PTY).
    pub fn for_stdout() -> Style {
        let no_color = std::env::var_os("NO_COLOR");
        let term = std::env::var_os("TERM");
        let session = std::env::var_os("SHOGEN_SESSION");
        Style {
            color: should_color(
                std::io::stdout().is_terminal(),
                no_color.as_deref(),
                term.as_deref(),
                session.as_deref(),
            ),
        }
    }

    fn paint(self, code: &str, text: &str) -> String {
        if !self.color || text.is_empty() {
            return text.to_string();
        }
        format!("\x1b[{code}m{text}\x1b[0m")
    }

    pub fn bold(self, text: &str) -> String {
        self.paint("1", text)
    }

    pub fn dim(self, text: &str) -> String {
        self.paint("2", text)
    }

    pub fn red(self, text: &str) -> String {
        self.paint("31", text)
    }

    pub fn bold_red(self, text: &str) -> String {
        self.paint("1;31", text)
    }

    pub fn green(self, text: &str) -> String {
        self.paint("32", text)
    }

    pub fn yellow(self, text: &str) -> String {
        self.paint("33", text)
    }

    pub fn bold_yellow(self, text: &str) -> String {
        self.paint("1;33", text)
    }

    pub fn cyan(self, text: &str) -> String {
        self.paint("36", text)
    }
}

fn should_color(
    is_tty: bool,
    no_color: Option<&OsStr>,
    term: Option<&OsStr>,
    session: Option<&OsStr>,
) -> bool {
    if !is_tty {
        return false;
    }
    if no_color.is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if term == Some(OsStr::new("dumb")) {
        return false;
    }
    if session.is_some_and(|v| !v.is_empty()) {
        return false;
    }
    true
}

/// Pad plain `text` on the right to `width` characters, keeping trailing
/// spaces outside ANSI escape sequences emitted by `paint`.
pub fn padded(text: &str, width: usize, paint: impl FnOnce(&str) -> String) -> String {
    let pad = width.saturating_sub(text.chars().count());
    format!("{}{}", paint(text), " ".repeat(pad))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_color_respects_tty_and_env_guards() {
        fn s(v: &str) -> Option<&OsStr> {
            Some(OsStr::new(v))
        }
        assert!(should_color(true, None, s("xterm-256color"), None));
        assert!(should_color(true, s(""), s("xterm-256color"), s("")));
        assert!(!should_color(false, None, s("xterm-256color"), None));
        assert!(!should_color(true, s("1"), s("xterm-256color"), None));
        assert!(!should_color(true, None, s("dumb"), None));
        assert!(!should_color(true, None, s("xterm-256color"), s("agent-1")));
    }

    #[test]
    fn plain_returns_text_unchanged() {
        let s = Style::PLAIN;
        assert_eq!(s.bold("alpha"), "alpha");
        assert_eq!(s.dim("0"), "0");
        assert_eq!(s.red("fail"), "fail");
        assert_eq!(s.bold_red("Needs you:"), "Needs you:");
        assert_eq!(s.green("Ready 2"), "Ready 2");
        assert_eq!(s.yellow("Blocked 1"), "Blocked 1");
        assert_eq!(s.bold_yellow("Needs you:"), "Needs you:");
        assert_eq!(s.cyan("In progress 1"), "In progress 1");
        assert_eq!(padded("T-5", 6, |t| s.green(t)), "T-5   ");
    }

    #[test]
    fn color_wraps_text_and_keeps_padding_outside_escapes() {
        let s = Style::COLOR;
        assert_eq!(s.bold("alpha"), "\x1b[1malpha\x1b[0m");
        assert_eq!(s.green("Ready 2"), "\x1b[32mReady 2\x1b[0m");
        assert_eq!(s.cyan("In progress 1"), "\x1b[36mIn progress 1\x1b[0m");
        assert_eq!(s.yellow("Blocked 1"), "\x1b[33mBlocked 1\x1b[0m");
        assert_eq!(s.red("Check failed 1"), "\x1b[31mCheck failed 1\x1b[0m");
        assert_eq!(s.dim("·"), "\x1b[2m·\x1b[0m");
        assert_eq!(s.green(""), "");
        assert_eq!(padded("T-5", 6, |t| s.green(t)), "\x1b[32mT-5\x1b[0m   ");
    }
}
