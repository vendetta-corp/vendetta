//! The 12 project colours' names.

/// The 12 project colours' names, by index: hue `45 + 30 × color` degrees,
/// amber round to orange.
pub const PROJECT_COLOR_NAMES: [&str; 12] = [
    "Amber", "Lime", "Green", "Emerald", "Teal", "Sky", "Blue", "Indigo", "Violet", "Magenta",
    "Rose", "Orange",
];

/// A project colour's name; any index wraps round the 12.
pub fn project_color_name(color: u32) -> &'static str {
    PROJECT_COLOR_NAMES[color as usize % PROJECT_COLOR_NAMES.len()]
}
