//! The language of the page. Winc itself reports only its own two languages, so this asks the system.

use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    Korean,
}

impl Language {
    /// Reads the `language` setting of the plugin. Anything but a fixed choice follows the system.
    pub fn of_setting(setting: Option<&str>) -> Self {
        match setting {
            Some("en") => Self::English,
            Some("ko") => Self::Korean,
            _ => Self::of_tag(&system().unwrap_or_default()),
        }
    }

    fn of_tag(tag: &str) -> Self {
        match tag.split(['-', '_', '.']).next() {
            Some("ko") => Self::Korean,
            _ => Self::English,
        }
    }

    pub fn pick(self, english: &'static str, korean: &'static str) -> &'static str {
        match self {
            Self::English => english,
            Self::Korean => korean,
        }
    }
}

/// The preferred language of the user, such as `ko-KR` or `ko_KR.UTF-8`.
fn system() -> Option<String> {
    if cfg!(target_os = "macos") {
        // Programs started from the Dock have no LANG.
        let output = Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output();
        let list = String::from_utf8(output.ok()?.stdout).ok()?;
        let first = list
            .lines()
            .map(|line| line.trim().trim_matches([',', '"']));
        return first
            .filter(|line| !line.is_empty() && !line.starts_with(['(', ')']))
            .map(str::to_owned)
            .next();
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_korean_systems_get_korean() {
        for tag in ["ko", "ko-KR", "ko_KR.UTF-8"] {
            assert_eq!(Language::of_tag(tag), Language::Korean);
        }
        for tag in ["", "C", "en-US", "zh-Hans-CN", "kok-IN"] {
            assert_eq!(Language::of_tag(tag), Language::English);
        }
    }
}
