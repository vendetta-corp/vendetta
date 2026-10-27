//! While the overlay shows, a Hyprland bind cancels the recording; the
//! overlay itself never takes the keyboard. The bind lives in Hyprland's Lua
//! state, kept alive by this process: should it end without removing the
//! bind, Hyprland drops it on its own within seconds.
use anyhow::{Result, ensure};
use muxscope_hyprland_ui::hyprland;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// The plugin's executable, which the plugin names for its frontend.
const PLUGIN_ENV: &str = "MUXSCOPE_DICTATION_PLUGIN";
/// How often the bind is told this process still shows the overlay. Hyprland
/// drops it after two of its checks pass without word.
const KEEP: Duration = Duration::from_millis(400);
const CHECK_MS: u32 = 1_000;
/// Removes the bind, if this frontend's is still there.
const STOP: &str = "if muxscope_dictation_cancel then muxscope_dictation_cancel.stop() end";
const ALIVE: &str = "if muxscope_dictation_cancel then muxscope_dictation_cancel.alive = true end";

/// A key Hyprland's `hl.bind` understands, such as "Escape" or "SUPER + C",
/// or empty for none. Nothing else may reach Hyprland's Lua.
pub fn valid_key(key: &str) -> bool {
    key.len() <= 64
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '+' | '_'))
}

/// The bind, while it exists.
pub struct Cancel {
    stop: Arc<AtomicBool>,
}

impl Cancel {
    /// Bind `key` to run `muxscope-dictation cancel`.
    pub fn bind(key: &str) -> Result<Self> {
        ensure!(
            valid_key(key) && !key.trim().is_empty(),
            "Invalid cancel key"
        );
        let program = std::env::var(PLUGIN_ENV).unwrap_or_else(|_| "muxscope-dictation".into());
        eval(&arm(key, &format!("{} cancel", shell_quote(&program))))?;
        let stop = Arc::new(AtomicBool::new(false));
        {
            let stop = stop.clone();
            thread::Builder::new()
                .name("dictation-cancel".into())
                .spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        let _ = eval(ALIVE);
                        thread::sleep(KEEP);
                    }
                })?;
        }
        Ok(Self { stop })
    }
}

impl Drop for Cancel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Err(error) = eval(STOP) {
            eprintln!("muxscope-dictation-hyprland: {error:#}");
        }
    }
}

fn eval(code: &str) -> Result<()> {
    let reply = hyprland::request(&format!("eval {code}"))?;
    ensure!(
        reply.trim_ascii() == b"ok",
        "Hyprland refused the cancel key: {}",
        String::from_utf8_lossy(&reply).trim()
    );
    Ok(())
}

/// Lua that binds `key` to the shell `command`, replacing an earlier
/// session's bind, and drops it once its keepalive stops.
fn arm(key: &str, command: &str) -> String {
    format!(
        r#"if muxscope_dictation_cancel then muxscope_dictation_cancel.stop() end
local cancel = {{ alive = true }}
local bind = hl.bind({key}, hl.dsp.exec_cmd({command}), {{ description = "Cancel dictation" }})
local timer
timer = hl.timer(function()
  if cancel.alive then cancel.alive = false else cancel.stop() end
end, {{ timeout = {CHECK_MS}, type = "repeat" }})
function cancel.stop()
  bind:remove()
  timer:set_enabled(false)
  if muxscope_dictation_cancel == cancel then muxscope_dictation_cancel = nil end
end
muxscope_dictation_cancel = cancel"#,
        key = lua_string(key),
        command = lua_string(command),
    )
}

/// A Lua string literal of `value`, its bytes escaped outside printable ASCII.
fn lua_string(value: &str) -> String {
    let mut literal = String::from("\"");
    for byte in value.bytes() {
        match byte {
            b'"' | b'\\' => {
                literal.push('\\');
                literal.push(char::from(byte));
            }
            0x20..=0x7e => literal.push(char::from(byte)),
            _ => literal.push_str(&format!("\\{byte:03}")),
        }
    }
    literal.push('"');
    literal
}

/// One shell word for `value`.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_key_names_reach_lua_and_values_are_quoted() {
        assert!(valid_key("Escape"));
        assert!(valid_key("SUPER + SHIFT + C"));
        assert!(valid_key(""));
        assert!(!valid_key("Escape\") os.execute(\"x"));
        assert!(!valid_key("Escape\nx"));
        assert_eq!(lua_string("a\"b\\c\nd"), r#""a\"b\\c\010d""#);
        assert_eq!(lua_string("é"), r#""\195\169""#);
        assert_eq!(shell_quote("/it's here"), r#"'/it'\''s here'"#);
        let lua = arm("Escape", "'/bin/muxscope-dictation' cancel");
        assert!(
            lua.contains(
                r#"hl.bind("Escape", hl.dsp.exec_cmd("'/bin/muxscope-dictation' cancel")"#
            )
        );
        assert!(lua.contains("timeout = 1000"));
    }
}
