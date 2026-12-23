//! Workers' icons (docs/app-protocol.md, "Workers"): the built-in set, what
//! the coordinator takes, and what a client draws for a worker. The worker,
//! the coordinator, and the kit read them here.

/// The icons a worker may have besides one emoji, in the order Settings
/// offers them.
pub const WORKER_ICONS: [&str; 7] = [
    "linux",
    "apple",
    "desktop",
    "laptop",
    "server",
    "raspberry-pi",
    "cloud",
];

/// Whether `icon` is a built-in icon or one emoji: a single character as
/// people count them (joined and modified emoji are several code points), of
/// non-ASCII symbols with no letters, digits, spaces, or controls.
pub fn worker_icon_valid(icon: &str) -> bool {
    if WORKER_ICONS.contains(&icon) {
        return true;
    }
    use unicode_segmentation::UnicodeSegmentation;
    icon.len() <= 64
        && icon.graphemes(true).count() == 1
        && icon
            .chars()
            .all(|c| !c.is_ascii() && !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control())
}

/// The icon a client draws for a worker: its own, else `apple` on macOS and
/// `linux` on any other.
pub fn worker_icon<'a>(os: &str, icon: Option<&'a str>) -> &'a str {
    match icon.filter(|icon| worker_icon_valid(icon)) {
        Some(icon) => icon,
        None if os == "macos" => "apple",
        None => "linux",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_icon_is_a_built_in_one_or_one_emoji() {
        for good in ["raspberry-pi", "🦀", "👩🏽‍💻", "🇧🇬", "❤️", "👨‍👩‍👧‍👦"]
        {
            assert!(worker_icon_valid(good), "{good}");
        }
        let long = format!("🦀{}", "\u{200d}🦀".repeat(20));
        for bad in [
            "",
            "rocket",
            "a🦀",
            "🦀 🦀",
            "🦀🦀",
            "🇧🇬🇬🇷",
            "Ж",
            "\u{7}",
            &long,
        ] {
            assert!(!worker_icon_valid(bad), "{bad}");
        }
        assert_eq!(worker_icon("macos", None), "apple");
        assert_eq!(worker_icon("linux", None), "linux");
        assert_eq!(worker_icon("freebsd", Some("nope")), "linux");
        assert_eq!(worker_icon("linux", Some("cloud")), "cloud");
    }
}
