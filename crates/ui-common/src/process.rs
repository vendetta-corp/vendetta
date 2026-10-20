use std::fs;

/// The Linux start time of a process, empty when it is gone.
pub fn process_start(pid: u32) -> String {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            s.rsplit_once(')').map(|(_, tail)| {
                tail.split_whitespace()
                    .nth(19)
                    .unwrap_or_default()
                    .to_string()
            })
        })
        .unwrap_or_default()
}

pub fn boot_id() -> &'static str {
    static BOOT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .unwrap_or_default()
            .trim()
            .to_owned()
    });
    &BOOT
}

/// `socket,pid` of a tmux server extended with its process start time and the
/// boot, or empty when either is unknown.
pub fn server_identity(server: &str) -> String {
    let Some(pid) = server
        .rsplit_once(',')
        .and_then(|(_, pid)| pid.parse::<u32>().ok())
    else {
        return String::new();
    };
    let start = process_start(pid);
    if start.is_empty() || boot_id().is_empty() {
        String::new()
    } else {
        format!("{server},{start},{}", boot_id())
    }
}
