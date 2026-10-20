// omp prefixes its OSC title with branding, a live spinner, or an input marker.
// Consumers already supply provider and lifecycle state beside the title.
pub fn omp_title(terminal: &str) -> String {
    let title = terminal.trim();
    let title = title
        .strip_prefix("π ")
        .or_else(|| title.strip_prefix("\u{e22c} "))
        .unwrap_or(title);
    let title = title
        .trim_start_matches(|c: char| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c))
        .trim();
    title.strip_prefix("> ").unwrap_or(title).trim().to_owned()
}
