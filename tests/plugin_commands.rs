//! `vendetta NAME` runs the commands plugins register, with no worker
//! running: the plugin's command gets its stdin and its arguments after the
//! global options, and passes its exit code back; `--help` reaches it; help
//! lists it; a name built into vendetta is refused and reported.

use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

const PLUGIN: &str = r#"if [ "$1" = cmd ]; then
  shift
  printf 'argv:'; for argument in "$@"; do printf '[%s]' "$argument"; done
  printf '\nstdin:'; cat
  exit 7
fi
cat >/dev/null
"#;

fn vendetta(home: &Path, arguments: &[&str], input: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vendetta"));
    command.args(arguments);
    for (name, folder) in [
        ("HOME", "home"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_RUNTIME_DIR", "runtime"),
    ] {
        let folder = home.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        command.env(name, folder);
    }
    for name in ["TMUX", "TMUX_PANE", "VENDETTA_CONFIG"] {
        command.env_remove(name);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn a_plugin_command_gets_stdin_and_arguments_and_passes_its_exit_code_back() {
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path();
    let script = home.join("echo.sh");
    std::fs::write(&script, PLUGIN).unwrap();
    let config = home.join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[plugins.echo]\ncommand = [\"/bin/sh\", \"{}\"]\n\
             [[plugins.echo.commands]]\nname = \"echo-in\"\ndescription = \"Says what it got\"\nargs = [\"cmd\"]\n",
            script.display()
        ),
    )
    .unwrap();
    let config = config.to_str().unwrap();

    let ran = vendetta(
        home,
        &["--config", config, "echo-in", "a b", "--flag"],
        "from stdin\n",
    );
    assert_eq!(ran.status.code(), Some(7), "{ran:?}");
    assert_eq!(
        text(&ran.stdout),
        format!("argv:[--config][{config}][a b][--flag]\nstdin:from stdin\n")
    );
    let help = vendetta(home, &["--config", config, "echo-in", "--help"], "");
    assert_eq!(help.status.code(), Some(7), "{help:?}");
    assert!(text(&help.stdout).contains("[--help]\n"), "{help:?}");
    let listed = vendetta(home, &["--config", config, "--help"], "");
    assert!(listed.status.success(), "{listed:?}");
    let listed = text(&listed.stdout);
    let (_, plugins) = listed
        .split_once("Plugin commands:")
        .unwrap_or_else(|| panic!("{listed}"));
    assert!(
        plugins.contains("echo-in  Says what it got") && plugins.contains("tui "),
        "{listed}"
    );
    assert_eq!(
        vendetta(home, &["--config", config, "missing"], "")
            .status
            .code(),
        Some(2)
    );

    // A built-in's name is never a plugin's; config check says so.
    let clash = home.join("clash.toml");
    std::fs::write(
        &clash,
        format!(
            "[plugins.echo]\ncommand = [\"/bin/sh\", \"{}\"]\n\
             [[plugins.echo.commands]]\nname = \"agent\"\ndescription = \"Not this\"\n",
            script.display()
        ),
    )
    .unwrap();
    let clash = clash.to_str().unwrap();
    let checked = vendetta(home, &["--config", clash, "config", "check"], "");
    assert!(checked.status.success(), "{checked:?}");
    assert!(
        text(&checked.stderr).contains("agent is built into vendetta"),
        "{checked:?}"
    );
    let listed = vendetta(home, &["--config", clash, "--help"], "");
    assert!(!text(&listed.stdout).contains("Not this"));
}
