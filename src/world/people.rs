//! People for the World's workers: the admin's login name, a registry of
//! people, a raw caller on a link socket, and a person's worker in the
//! admin's folders, as `vendetta people add` and `vendetta person` lay them out.

use super::worker::Worker;
use super::*;
use std::sync::Arc;

/// The login name the admin's worker runs as: its people's links name it.
pub(crate) fn admin() -> String {
    let id = std::process::Command::new("id")
        .arg("-un")
        .output()
        .unwrap();
    String::from_utf8(id.stdout).unwrap().trim().to_owned()
}

/// The admin's registry in `state`: `people`, each ready, by name and display name.
pub(crate) fn registry(state: &Path, people: &[(&str, &str)]) {
    private(state);
    let instances: Vec<Value> = people
        .iter()
        .zip(18744u16..)
        .map(|((name, display), port)| {
            json!({"name": name, "port": port, "public_url": format!("wss://test.ts.net:{port}/v1"),
                   "state": "ready", "created": "2026-11-22T00:00:00Z", "display_name": display,
                   "master": false})
        })
        .collect();
    std::fs::write(
        state.join("instances.json"),
        json!({ "instances": instances }).to_string(),
    )
    .unwrap();
}

/// Person `name`'s worker, in their folders under the admin's (`admin`'s
/// instance) and linked to it. `prepare` gets their instance and folder
/// before it starts, and gives what their config adds.
pub(super) fn person(
    admin: &Worker,
    name: &str,
    prepare: impl FnOnce(&Arc<vendetta_instance::Instance>, &Path) -> String,
) -> Worker {
    let state = admin.run(vendetta_protocol_rt::state_directory);
    let runtime = PathBuf::from(admin.instance.var_os("XDG_RUNTIME_DIR").unwrap());
    let (dir, instance) = super::worker::folders(name);
    let root = state.join("people").join(name);
    let theirs = runtime.join("vendetta/people").join(name);
    for folder in [
        root.join("state/vendetta"),
        root.join("config/vendetta"),
        theirs.clone(),
    ] {
        for folder in folder.ancestors().take(3) {
            private(folder);
        }
    }
    instance.set_var("XDG_STATE_HOME", root.join("state").as_os_str());
    instance.set_var("XDG_RUNTIME_DIR", theirs.as_os_str());
    // Their config where a person's worker reads its `[person]`.
    instance.set_var("XDG_CONFIG_HOME", root.join("config").as_os_str());
    let path = dir.path().to_path_buf();
    std::os::unix::fs::symlink(
        path.join("config.toml"),
        root.join("config/vendetta/config.toml"),
    )
    .unwrap();
    private(&path.join("agents"));
    let config = format!(
        "[person]\nname = {name:?}\nadmin = {:?}\nroot = {root:?}\nlinks = {:?}\n\n[master]\n\n\
         [plugins.terminal-tmux]\nenabled = false\nsocket = {:?}\n\n{}",
        self::admin(),
        runtime.join("vendetta/links"),
        path.join("no-tmux"),
        prepare(&instance, &path),
    );
    Worker::start_in(instance, &path, Some(dir), &config, None).unwrap()
}

/// Waits until nobody serves `name`'s links in the admin's folders, their worker having left: only
/// then does its next one, as a process that ends takes them with it.
pub(crate) fn links_end(runtime: &Path, name: &str) {
    let links = std::fs::read_dir(runtime.join("vendetta/links").join(name)).unwrap();
    for link in links.map(|link| link.unwrap().path()) {
        wait("a link to end", || {
            std::os::unix::net::UnixStream::connect(&link).is_err()
        });
    }
}

/// One caller on a link socket a worker serves: hello as `claim`, then plain frames.
pub(crate) struct Linked(std::io::BufReader<std::os::unix::net::UnixStream>, u64);

impl Linked {
    /// The admin's socket for `caller`, once it serves it.
    pub(crate) fn to_admin(admin: &Worker, caller: &str, claim: &str) -> Self {
        let runtime = PathBuf::from(admin.instance.var_os("XDG_RUNTIME_DIR").unwrap());
        let link = runtime
            .join("vendetta/links")
            .join(self::admin())
            .join(format!("{caller}.sock"));
        // Its file is there before anybody listens.
        let mut stream = None;
        wait(&format!("{caller}'s link socket at the admin"), || {
            stream = std::os::unix::net::UnixStream::connect(&link).ok();
            stream.is_some()
        });
        Self::on(stream.unwrap(), claim)
    }

    pub(crate) fn open(path: &Path, claim: &str) -> Self {
        Self::on(
            std::os::unix::net::UnixStream::connect(path).unwrap(),
            claim,
        )
    }

    fn on(stream: std::os::unix::net::UnixStream, claim: &str) -> Self {
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .unwrap();
        let mut linked = Self(std::io::BufReader::new(stream), 0);
        linked
            .call(
                "hello",
                json!({"plugin": format!("peer:{claim}"), "protocol": 1}),
            )
            .unwrap();
        linked
    }

    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        use std::io::{BufRead, Write};
        self.1 += 1;
        let request = json!({"type": "request", "id": self.1, "method": method, "params": params});
        self.0
            .get_mut()
            .write_all(format!("{request}\n").as_bytes())
            .unwrap();
        loop {
            let mut line = String::new();
            assert!(
                self.0.read_line(&mut line).unwrap() > 0,
                "the link ended during {method}"
            );
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["id"] == self.1 {
                return match frame["error"].as_str() {
                    Some(error) => Err(error.to_owned()),
                    None => Ok(frame["result"].clone()),
                };
            }
        }
    }

    /// The kinds of the events told of up to the first `kind`, that one with them.
    pub(crate) fn events_until(&mut self, kind: &str) -> Vec<String> {
        use std::io::BufRead;
        let mut heard = Vec::new();
        while heard.last().is_none_or(|last| last != kind) {
            let mut line = String::new();
            let read = self.0.read_line(&mut line).unwrap();
            assert!(read > 0, "the link ended before {kind}");
            let frame: Value = serde_json::from_str(&line).unwrap();
            heard.extend(frame["event"]["kind"].as_str().map(str::to_owned));
        }
        heard
    }
}
