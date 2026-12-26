//! The keys as Hyprland binds, in its Lua state. The binds live while this
//! process says so: should it end without removing them, Hyprland drops them
//! on its own within seconds, as the dictation cancel key did.
use anyhow::{Context, Result, bail, ensure};
use std::hash::{DefaultHasher, Hash, Hasher};
use vendetta_ui_common::{desktop::descendant, hyprland};

/// How often Hyprland checks that this process still holds the binds; it drops
/// them after two checks pass without word.
const CHECK_MS: u32 = 1_000;
const STOP: &str = "if vendetta_shortcuts then vendetta_shortcuts.stop() end";
/// Fails once Hyprland lost the binds, as when its config reloads.
const ALIVE: &str = r#"assert(vendetta_shortcuts, "gone").alive = true"#;

/// Fails on a Hyprland whose Lua lacks what [`arm`] uses.
const LUA: &str =
    r#"assert(hl and hl.bind and hl.timer and hl.dsp and hl.dsp.exec_cmd, "no Lua binds")"#;

/// One key as Hyprland binds it, and the shell command it runs.
struct Bind {
    key: String,
    command: String,
    description: String,
}

/// Bring forward the window that holds process `pid`, its own or an
/// ancestor's; of several, the one focused most recently.
pub fn focus(pid: u32) -> Result<()> {
    let mut windows: Vec<hyprland::Window> = hyprland::query("clients")?;
    windows.retain(|window| window.pid > 1);
    windows.sort_by_key(|window| (window.focus_history < 0, window.focus_history));
    let window = windows
        .iter()
        .find(|window| u32::try_from(window.pid).is_ok_and(|window| descendant(pid, window)))
        .context("No desktop window holds that process")?;
    ensure!(
        hyprland::valid_address(&window.address),
        "Hyprland named an invalid window"
    );
    hyprland::dispatch(&format!(
        "hl.dsp.focus({{ window = \"address:{}\" }})",
        window.address
    ))
}

/// The process of the focused window; 0 with none.
pub fn focused() -> Result<u32> {
    let window: hyprland::Window = hyprland::query("activewindow")?;
    Ok(u32::try_from(window.pid).unwrap_or(0))
}

/// The binds as Lua that binds them, for [`load`].
pub fn encode(binds: &[crate::Bind]) -> Result<String> {
    let binds = binds
        .iter()
        .map(|bind| {
            Ok(Bind {
                key: key(&bind.key)?,
                command: command(&bind.run),
                description: bind.description.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(arm(&binds))
}

/// `alt+shift+a` as Hyprland names it: `ALT + SHIFT + A`.
pub fn key(key: &str) -> Result<String> {
    ensure!(
        vendetta_protocol::valid_key(key),
        "Hyprland has no key {key}"
    );
    let mut parts: Vec<&str> = key.split('+').collect();
    let name = parts.pop().unwrap_or_default();
    let name = match name {
        "escape" => "Escape".to_owned(),
        "return" | "enter" => "Return".to_owned(),
        "tab" => "Tab".to_owned(),
        "backspace" => "BackSpace".to_owned(),
        "delete" => "Delete".to_owned(),
        "insert" => "Insert".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "page_up" => "Prior".to_owned(),
        "page_down" => "Next".to_owned(),
        "up" | "down" | "left" | "right" | "print" => {
            let mut letters = name.chars();
            letters.next().map_or(String::new(), |first| {
                first.to_ascii_uppercase().to_string() + letters.as_str()
            })
        }
        single if single.len() == 1 => single.to_ascii_uppercase(),
        function if function.starts_with('f') && function[1..].parse::<u8>().is_ok() => {
            function.to_ascii_uppercase()
        }
        other => other.to_owned(),
    };
    let modifiers = parts.iter().map(|modifier| modifier.to_ascii_uppercase());
    Ok(modifiers
        .chain(std::iter::once(name))
        .collect::<Vec<_>>()
        .join(" + "))
}

/// The Lua that replaces the binds of an earlier call with `binds`, which
/// Hyprland drops once their keepalive stops. A key it does not have costs
/// that bind alone: `hl.bind` returns nothing, and the script's answer is an
/// error though it ran to its end. Its `mark` says that it did ([`armed`]).
fn arm(binds: &[Bind]) -> String {
    let mut held = String::new();
    for bind in binds {
        held.push_str(&format!(
            "hold(function() return hl.bind({}, hl.dsp.exec_cmd({}), {{ description = {} }}) end)\n",
            lua_string(&bind.key),
            lua_string(&bind.command),
            lua_string(&bind.description),
        ));
    }
    let mut mark = DefaultHasher::new();
    held.hash(&mut mark);
    let mut lua = format!(
        r#"-- Vendetta's desktop-wide keys, kept by vendetta-shortcuts.
if vendetta_shortcuts then vendetta_shortcuts.stop() end
local shortcuts = {{ mark = "{:016x}", alive = true, binds = {{}} }}
local failed
local function hold(bind)
  local ran, bound = pcall(bind)
  if not ran then failed = (failed and failed .. "; " or "") .. tostring(bound)
  elseif bound then table.insert(shortcuts.binds, bound) end
end
"#,
        mark.finish()
    );
    lua.push_str(&held);
    lua.push_str(&format!(
        r#"local timer
timer = hl.timer(function()
  if shortcuts.alive then shortcuts.alive = false else shortcuts.stop() end
end, {{ timeout = {CHECK_MS}, type = "repeat" }})
function shortcuts.stop()
  for _, bind in ipairs(shortcuts.binds) do bind:remove() end
  timer:set_enabled(false)
  if vendetta_shortcuts == shortcuts then vendetta_shortcuts = nil end
end
vendetta_shortcuts = shortcuts
if failed then error(failed, 0) end
"#
    ));
    lua
}

/// Lua that fails unless the script `lua`, from [`arm`], holds the keys now.
fn armed(lua: &str) -> Option<String> {
    let (mark, _) = lua.split_once("mark = \"")?.1.split_once('"')?;
    Some(format!(
        r#"assert(vendetta_shortcuts and vendetta_shortcuts.mark == "{mark}", "gone")"#
    ))
}

fn eval(code: &str) -> Result<()> {
    let reply = hyprland::request(&format!("eval {code}"))?;
    if reply.trim_ascii() != b"ok" {
        bail!("Hyprland: {}", String::from_utf8_lossy(&reply).trim());
    }
    Ok(())
}

/// Bind what `lua`, from [`arm`], names. A key Hyprland refuses is logged, in
/// its words, while the script holds the others: trying again would change
/// nothing.
pub fn load(lua: &str) -> Result<()> {
    let Err(error) = eval(lua) else {
        return Ok(());
    };
    match armed(lua) {
        Some(armed) if eval(&armed).is_ok() => {
            eprintln!("vendetta-shortcuts: a key is not bound: {error:#}");
            Ok(())
        }
        _ => Err(error),
    }
}

/// Whether a Hyprland desktop is running whose Lua can bind keys, and if not,
/// why: no desktop, or one without Lua binds.
pub fn ready() -> Result<()> {
    hyprland::request("version")?;
    eval(LUA).map_err(|error| {
        anyhow::anyhow!(
            "This Hyprland has no Lua binds (hl.bind, hl.timer); 0.57 has them: {error:#}"
        )
    })
}

/// Tell Hyprland the binds are still wanted; false once it no longer has them.
pub fn alive() -> bool {
    eval(ALIVE).is_ok()
}

pub fn stop() -> Result<()> {
    eval(STOP)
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

/// `argv` as one shell command, which Hyprland runs.
fn command(argv: &[String]) -> String {
    argv.iter()
        .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_as_hyprland_writes_them() {
        assert_eq!(key("alt+s").unwrap(), "ALT + S");
        assert_eq!(key("alt+shift+a").unwrap(), "ALT + SHIFT + A");
        assert_eq!(
            key("super+shift+ctrl+alt+g").unwrap(),
            "SUPER + SHIFT + CTRL + ALT + G"
        );
        assert_eq!(key("escape").unwrap(), "Escape");
        assert_eq!(key("ctrl+f12").unwrap(), "CTRL + F12");
        assert_eq!(key("super+grave").unwrap(), "SUPER + grave");
        assert!(key("Alt+S").is_err());
        assert!(key("alt+s\") os.execute(\"x").is_err());
    }

    #[test]
    fn only_quoted_values_reach_lua_and_the_shell() {
        let lua = encode(&[crate::Bind {
            key: "alt+s".into(),
            run: vec!["/it's here/vendetta".into(), "shortcut".into()],
            description: "Vendetta \"chooser\"".into(),
        }])
        .unwrap();
        assert!(lua.contains(
            r#"hl.bind("ALT + S", hl.dsp.exec_cmd("'/it'\\''s here/vendetta' 'shortcut'"), { description = "Vendetta \"chooser\"" })"#
        ), "{lua}");
        // One key Hyprland refuses ends no other's bind.
        assert!(lua.contains("hold(function() return hl.bind("), "{lua}");
        let armed = armed(&lua).unwrap();
        assert!(
            lua.contains(&armed[armed.find("mark == ").unwrap() + 8..][..18]),
            "{armed}"
        );
        assert!(lua.starts_with("-- Vendetta's") && lua.contains("timeout = 1000"));
        assert_eq!(lua_string("é\n"), r#""\195\169\010""#);
    }
}
