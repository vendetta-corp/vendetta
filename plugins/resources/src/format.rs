//! Figures as the page words them (docs/dev/plugin-ui-resources.md, "Figures"):
//! one unit scheme everywhere, so a value that updates keeps its shape.

const KIB: f64 = 1024.0;
const MIB: f64 = KIB * 1024.0;
const GIB: f64 = MIB * 1024.0;
const TIB: f64 = GIB * 1024.0;

/// A share as a whole percent: `34%`.
pub fn percent(share: f64) -> String {
    format!("{}%", (share.clamp(0.0, 10.0) * 100.0).round() as u64)
}

/// Bytes: MiB under 1 GiB, GiB with one decimal under 100 and whole above,
/// TiB from 1024 GiB.
pub fn bytes(value: u64) -> String {
    let value = value as f64;
    if value >= TIB {
        format!("{:.1} TiB", value / TIB)
    } else if value >= 100.0 * GIB {
        format!("{} GiB", (value / GIB).round() as u64)
    } else if value >= GIB {
        format!("{:.1} GiB", value / GIB)
    } else if value >= 100.0 * MIB {
        format!("{} MiB", (value / MIB).round() as u64)
    } else if value >= MIB {
        format!("{:.1} MiB", value / MIB)
    } else {
        format!("{} KiB", (value / KIB).round() as u64)
    }
}

/// `used / total` in the total's unit, so both read alike: `19.1 / 31.2 GiB`.
pub fn used_of(used: u64, total: u64) -> String {
    let whole = bytes(total);
    let (_, unit) = whole.rsplit_once(' ').unwrap_or(("", "B"));
    let scale = match unit {
        "TiB" => TIB,
        "GiB" => GIB,
        "MiB" => MIB,
        _ => KIB,
    };
    let number = |value: u64| {
        let value = value as f64 / scale;
        if unit == "GiB" && total as f64 >= 100.0 * GIB || unit == "KiB" {
            format!("{}", value.round() as u64)
        } else {
            format!("{value:.1}")
        }
    };
    if used == 0 {
        format!("0 / {whole}")
    } else {
        format!("{} / {whole}", number(used))
    }
}

/// Bytes a second: MB/s with one decimal, KB/s under 1 MB/s.
pub fn rate(per_second: f64) -> String {
    if per_second >= 1_000_000.0 {
        format!("{:.1} MB/s", per_second / 1_000_000.0)
    } else {
        format!("{} KB/s", (per_second / 1000.0).round() as u64)
    }
}

/// Uptime: `3 d 4 h`, `5 h 12 m`, `12 m`.
pub fn uptime(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    if days > 0 {
        format!("{days} d {hours} h")
    } else if hours > 0 {
        format!("{hours} h {minutes} m")
    } else {
        format!("{minutes} m")
    }
}

/// A load average: two decimals.
pub fn load(value: f64) -> String {
    format!("{value:.2}")
}

/// `1 host`, `3 hosts`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_follow_one_scheme() {
        assert_eq!(percent(0.344), "34%");
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(1.0), "100%");
        assert_eq!(bytes(512 * 1024), "512 KiB");
        assert_eq!(bytes((88.4 * MIB) as u64), "88.4 MiB");
        assert_eq!(bytes(612 * 1024 * 1024), "612 MiB");
        assert_eq!(bytes((19.14 * GIB) as u64), "19.1 GiB");
        assert_eq!(bytes((210.4 * GIB) as u64), "210 GiB");
        assert_eq!(bytes((1.8 * TIB) as u64), "1.8 TiB");
        assert_eq!(
            used_of((19.1 * GIB) as u64, (31.2 * GIB) as u64),
            "19.1 / 31.2 GiB"
        );
        assert_eq!(
            used_of((612.0 * MIB) as u64, 4 * GIB as u64),
            "0.6 / 4.0 GiB"
        );
        assert_eq!(used_of(0, 512 * MIB as u64), "0 / 512 MiB");
        assert_eq!(rate(1_234_567.0), "1.2 MB/s");
        assert_eq!(rate(340_400.0), "340 KB/s");
        assert_eq!(rate(0.0), "0 KB/s");
        assert_eq!(uptime(3 * 86_400 + 4 * 3600 + 59), "3 d 4 h");
        assert_eq!(uptime(5 * 3600 + 12 * 60), "5 h 12 m");
        assert_eq!(uptime(12 * 60 + 5), "12 m");
        assert_eq!(load(1.2), "1.20");
        assert_eq!(count(1, "host", "hosts"), "1 host");
        assert_eq!(count(3, "host", "hosts"), "3 hosts");
    }
}
