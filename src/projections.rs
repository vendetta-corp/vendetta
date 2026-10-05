//! Ordinary project tabs are disposable nested clients, never agent storage.
use crate::managed::{queue, quote};
use crate::tmux::{Pane, TerminalRef, Tmux};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

const OPTION: &str = "@muxscope_projection";
const PENDING: &str = "@muxscope_projection_pending";
const HOOK_INDEX: u32 = 982341;
const PUBLIC_HOOKS: &[&str] = &[
    "client-session-changed",
    "client-detached",
    "pane-exited",
    "after-kill-pane",
    "window-unlinked",
];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Projection {
    owner: String,
    public: String,
    session: String,
    window: String,
    pane: String,
    pid: u32,
    start: String,
    source: TerminalRef,
    source_pid: u32,
    source_start: String,
    opener_pid: u32,
    opener_start: String,
    awaiting_attach: bool,
}

pub(crate) fn is_artifact(metadata: &str, server: &str, pane: &Pane) -> bool {
    if metadata.is_empty() {
        return false;
    }
    match serde_json::from_str::<Projection>(metadata) {
        Ok(record) => {
            crate::managed::valid_owner(&record.owner)
                && record.public == server
                && record.window == pane.window
                && record.pane == pane.id
                && record.pid == pane.pid
                && !record.start.is_empty()
                && (crate::codex::process_start(record.pid) == record.start
                    || (pane.dead && crate::history::process_exited(record.pid, &record.start)))
        }
        // An incomplete creation is not an ordinary user terminal.
        Err(_) => true,
    }
}

fn records(tmux: &Tmux) -> Result<Vec<Projection>> {
    if !tmux.server_running()? {
        return Ok(Vec::new());
    }
    let server = tmux.server_key()?;
    let format = "#{session_id}\x1f#{window_id}\x1f#{pane_id}\x1f#{pane_pid}\x1f#{window_panes}\x1f#{window_linked}\x1f#{@muxscope_projection}\x1f#{pane_dead}";
    let raw = tmux.call(&[
        "if-shell",
        "-F",
        "#{session_id}",
        &queue(&["list-panes", "-a", "-F", format]),
    ])?;
    let mut result = Vec::new();
    for line in raw.lines() {
        let fields: Vec<_> = line.split('\x1f').collect();
        ensure!(fields.len() == 8, "Invalid projection discovery");
        let Ok(record) = serde_json::from_str::<Projection>(fields[6]) else {
            continue;
        };
        if crate::managed::valid_owner(&record.owner)
            && record.public == server
            && record.session == fields[0]
            && record.window == fields[1]
            && record.pane == fields[2]
            && fields[3].parse::<u32>().ok() == Some(record.pid)
            && fields[4] == "1"
            && fields[5] == "0"
            && !record.start.is_empty()
            && (crate::codex::process_start(record.pid) == record.start
                || (fields[7] == "1" && crate::history::process_exited(record.pid, &record.start)))
        {
            result.push(record);
        }
    }
    Ok(result)
}

fn source_live(record: &Projection) -> Result<bool> {
    let tmux = match record.source.tmux() {
        Ok(tmux) => tmux,
        Err(_) => return Ok(false),
    };
    Ok(tmux.raw_panes()?.iter().any(|pane| {
        pane.location() == record.source
            && !pane.dead
            && pane.pid == record.source_pid
            && pane.managed_project.is_some()
            && crate::codex::process_start(pane.pid) == record.source_start
    }))
}

pub(crate) fn locations(tmux: &Tmux) -> Result<Vec<(String, TerminalRef)>> {
    let mut locations = Vec::new();
    for record in records(tmux)? {
        if source_live(&record)? {
            locations.push((record.window, record.source));
        }
    }
    Ok(locations)
}

fn hook_command(public: &Tmux) -> Result<String> {
    Ok(queue(&[
        std::env::current_exe()?
            .to_str()
            .context("Non-UTF8 executable")?,
        "--socket",
        public.socket.to_str().context("Non-UTF8 public socket")?,
        "projection-cleanup",
        "--server",
        &public.server_key()?,
    ]))
}

fn install_hook(server: &Tmux, hook: &str, command: &str, session: Option<&str>) -> Result<()> {
    let scope: &[&str] = match session {
        Some(session) => &["-t", session],
        None => &["-g"],
    };
    let call = |verb, option: &str| {
        let mut args = vec![verb];
        args.extend_from_slice(scope);
        args.push(option);
        server.call(&args)
    };
    let indexed = format!("{hook}[{HOOK_INDEX}]");
    let existing = call("show-hooks", &indexed)?;
    // Never overwrite a user hook, even at our reserved index. Keep the marker
    // in the same scope: a local override does not inherit the global array.
    let marker = format!("@muxscope_hook_{hook}");
    let mut marker_args = vec!["show-options", "-qv"];
    marker_args.extend_from_slice(scope);
    marker_args.push(&marker);
    let owned = server.call(&marker_args)?;
    // tmux prints the requested indexed name even when that element is unset.
    // Only a command after the name occupies the slot.
    if !existing.trim().is_empty() && existing.trim() != indexed {
        ensure!(
            !owned.trim().is_empty() && existing.trim() == owned.trim(),
            "Projection hook index is occupied or changed"
        );
    }
    let mut args = vec!["set-hook"];
    args.extend_from_slice(scope);
    args.extend([&indexed, command]);
    server.call(&args)?;
    let installed = call("show-hooks", &indexed)?;
    let mut args = vec!["set-option"];
    args.extend_from_slice(scope);
    args.extend([&marker, installed.trim()]);
    server.call(&args)?;
    Ok(())
}

fn install_hooks(server: &Tmux, public: &Tmux, hooks: &[&str]) -> Result<()> {
    let command = format!("run-shell -b {}", quote(&hook_command(public)?));
    let sessions = server.call(&["list-sessions", "-F", "#{session_id}"])?;
    for hook in hooks {
        install_hook(server, hook, &command, None)?;
        // A session-local hook suppresses the entire global array. Cover every
        // existing session, not just the projection's destination: switching
        // away dispatches client-session-changed in the new client's session.
        // Sessions without overrides must retain ordinary global inheritance.
        for session in sessions.lines() {
            if !server
                .call(&["show-hooks", "-t", session, hook])?
                .trim()
                .is_empty()
            {
                install_hook(server, hook, &command, Some(session))?;
            }
        }
    }
    Ok(())
}

fn navigate(public: &Tmux, client: Option<&str>, target: &str) -> Result<()> {
    if let Some(client) = client {
        public.jump(Some(client), target)
    } else {
        let status = public
            .command()
            .env_remove("TMUX")
            .args(["attach-session", "-t", target])
            .status()?;
        ensure!(status.success(), "Project attachment failed");
        Ok(())
    }
}

fn reconcile_locked(public: &Tmux) -> Result<()> {
    let clients = public.call(&["list-clients", "-F", "#{session_id}"])?;
    let pending = public.call(&["show-options", "-gqv", PENDING])?;
    for mut record in records(public)? {
        let in_use = clients.lines().any(|session| session == record.session);
        if in_use && record.awaiting_attach {
            record.awaiting_attach = false;
            public.call(&[
                "set-option",
                "-w",
                "-t",
                &record.window,
                OPTION,
                &serde_json::to_string(&record)?,
            ])?;
        }
        let attaching = record.awaiting_attach
            && crate::codex::process_start(record.opener_pid) == record.opener_start;
        let retain = (in_use || attaching) && source_live(&record)?;
        let settle = pending.trim() == record.owner
            && (!retain
                || (!record.opener_start.is_empty()
                    && crate::history::process_exited(record.opener_pid, &record.opener_start)));
        if retain && !settle {
            continue;
        }
        // A complete, exact record proves the creation outcome when its opener
        // exits or this queue closes the creation. Never remove that proof
        // without settling its matching fence; unknown records stay fenced.
        // Revalidate root ownership, links and the server in the mutation queue.
        let (_, server_pid, _, _) = crate::history::server_parts(&record.public)
            .context("Missing projection server identity")?;
        let checks = [
            format!("#{{==:#{{pid}},{server_pid}}}"),
            format!("#{{==:#{{pane_pid}},{}}}", record.pid),
            "#{==:#{window_panes},1}".to_owned(),
            "#{==:#{window_linked},0}".to_owned(),
        ];
        let condition = checks
            .into_iter()
            .reduce(|left, right| format!("#{{&&:{left},{right}}}"))
            .context("Missing projection guard")?;
        let clear = queue(&[
            "if-shell",
            "-F",
            &format!("#{{==:#{{{PENDING}}},{}}}", record.owner),
            &queue(&["set-option", "-gu", PENDING]),
        ]);
        let action = if retain {
            clear
        } else {
            let close = queue(&[
                "kill-window",
                "-t",
                &format!("{}:{}", record.session, record.window),
            ]);
            if settle {
                // Closing and settling share one tmux queue: another opener
                // crash must not leave a fence whose proof was just removed.
                format!("{close} ; {clear}")
            } else {
                close
            }
        };
        public.call(&["if-shell", "-F", "-t", &record.pane, &condition, &action])?;
    }
    Ok(())
}

pub(crate) fn cleanup(public: &Tmux, expected: &str) -> Result<()> {
    let _lock = crate::managed::lock()?;
    ensure!(
        public.server_key()? == expected,
        "Public server changed; refusing projection cleanup"
    );
    reconcile_locked(public)
}

pub(crate) fn open(public: &Tmux, client: Option<&str>, source: &Pane) -> Result<()> {
    ensure!(
        source.namespace()
            == crate::managed::canonical_socket(&public.socket)?
                .to_str()
                .context("Non-UTF8 public socket")?,
        "Managed terminal belongs to another public namespace"
    );
    let _lock = crate::managed::lock()?;
    let project = source.project();
    ensure!(
        !project.is_empty()
            && !project.contains([':', '.'])
            && !project.chars().any(char::is_control),
        "Invalid project session name"
    );
    if !public.server_running()? {
        ensure!(client.is_none(), "Originating public client disappeared");
        public.call(&[
            "new-session",
            "-d",
            "-s",
            project,
            "-c",
            &source.cwd.replace('#', "##"),
        ])?;
    }
    let public_server = public.server_key()?;
    let (_, public_pid, _, _) =
        crate::history::server_parts(&public_server).context("Missing public server lifetime")?;
    let public_condition = format!("#{{==:#{{pid}},{public_pid}}}");
    let physical = source.tmux()?;
    let current = physical
        .raw_panes()?
        .into_iter()
        .find(|pane| pane.location() == source.location() && pane.pid == source.pid && !pane.dead)
        .context("Managed source disappeared")?;
    let source_start = crate::codex::process_start(current.pid);
    ensure!(!source_start.is_empty(), "Managed source root unavailable");
    if let Some(client) = client {
        let clients = public.call(&["list-clients", "-F", "#{client_name}"])?;
        ensure!(
            clients.lines().any(|name| name == client),
            "Originating client disappeared"
        );
    }
    install_hooks(public, public, PUBLIC_HOOKS)?;
    if physical.socket != public.socket {
        install_hooks(
            &physical,
            public,
            &[
                "pane-exited",
                "after-kill-pane",
                "window-unlinked",
                "session-closed",
            ],
        )?;
    }
    reconcile_locked(public)?;
    for record in records(public)? {
        if record.source == source.location() && source_live(&record)? {
            let target = format!("{}:{}.{}", record.session, record.window, record.pane);
            drop(_lock);
            return navigate(public, client, &target);
        }
    }
    ensure!(
        public
            .call(&["show-options", "-gqv", PENDING])?
            .trim()
            .is_empty(),
        "Projection creation is uncertain; refusing duplicate tab"
    );
    let sessions = public.call(&[
        "list-sessions",
        "-F",
        "#{session_id}\x1f#{session_name}\x1f#{@muxscope_storage}",
    ])?;
    let session = sessions
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split('\x1f').collect();
            (fields.len() == 3 && fields[1] == project && fields[2].is_empty())
                .then(|| fields[0].to_owned())
        })
        .next();
    let created_session = session.is_none();
    let session = match session {
        Some(session) => session,
        None => public
            .call(&[
                "if-shell",
                "-F",
                &public_condition,
                &queue(&[
                    "new-session",
                    "-d",
                    "-P",
                    "-F",
                    "#{session_id}",
                    "-s",
                    project,
                    "-c",
                    &source.cwd.replace('#', "##"),
                ]),
            ])?
            .trim()
            .to_owned(),
    };
    ensure!(
        public.server_key()? == public_server && session.starts_with('$'),
        "Public project changed before projection creation"
    );
    if created_session {
        // User session-created hooks may have installed local overrides.
        let command = format!("run-shell -b {}", quote(&hook_command(public)?));
        for hook in PUBLIC_HOOKS {
            if !public
                .call(&["show-hooks", "-t", &session, hook])?
                .trim()
                .is_empty()
            {
                install_hook(public, hook, &command, Some(&session))?;
            }
        }
    }
    let owner = format!("v1-{}", crate::managed::nonce()?);
    public.call(&["set-option", "-g", PENDING, &owner])?;
    let channel = format!("muxscope-projection-{}", crate::managed::nonce()?);
    let socket = public.socket.to_str().context("Non-UTF8 public socket")?;
    let backing = physical
        .socket
        .to_str()
        .context("Non-UTF8 physical socket")?;
    let (_, backing_pid, _, _) =
        crate::history::server_parts(&source.server).context("Missing source server lifetime")?;
    let attach_condition = format!(
        "#{{&&:#{{==:#{{pid}},{backing_pid}}},#{{==:#{{pane_pid}},{}}}}}",
        source.pid
    );
    let attach = source.location().target;
    let attach_command = queue(&["attach-session", "-t", &attach]);
    let creation = queue(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{window_id}\x1f#{pane_id}\x1f#{pane_pid}",
        "-t",
        &format!("{session}:"),
        "-n",
        "Agent",
        "-c",
        &source.cwd.replace('#', "##"),
        "--",
        "/bin/sh",
        "-c",
        "tmux -S \"$1\" if-shell -F -t \"$TMUX_PANE\" '#{==:#{@muxscope_projection},}' \"set-option -w -t $TMUX_PANE @muxscope_projection $5\"; if timeout 15s tmux -S \"$1\" wait-for \"$2\"; then exec env -u TMUX tmux -S \"$3\" if-shell -F -t \"$4\" \"$6\" \"$7\"; else exec tmux -S \"$1\" kill-pane -t \"$TMUX_PANE\"; fi",
        "muxscope-projection",
        socket,
        &channel,
        backing,
        &attach,
        &owner,
        &attach_condition,
        &attach_command,
    ]);
    let raw = public
        .call(&["if-shell", "-F", &public_condition, &creation])
        .context("Projection creation uncertain; do not replay")?;
    let fields: Vec<_> = raw.trim_end().split('\x1f').collect();
    ensure!(
        fields.len() == 3,
        "Projection identity unavailable; do not replay"
    );
    let pid = fields[2].parse()?;
    let start = crate::codex::process_start(pid);
    ensure!(
        !start.is_empty(),
        "Projection gate disappeared; do not replay"
    );
    ensure!(
        public.server_key()? == public_server,
        "Public server changed; gate remains closed"
    );
    let record = Projection {
        owner,
        public: public_server,
        session,
        window: fields[0].into(),
        pane: fields[1].into(),
        pid,
        start,
        source: source.location(),
        source_pid: source.pid,
        source_start,
        opener_pid: std::process::id(),
        opener_start: crate::codex::process_start(std::process::id()),
        awaiting_attach: true,
    };
    ensure!(
        source_live(&record)?,
        "Managed source changed; projection gate remains closed"
    );
    let condition = format!("#{{&&:{public_condition},#{{==:#{{pane_pid}},{pid}}}}}");
    let install = format!(
        "{} ; {} ; {} ; display-message -p projection-ready",
        queue(&[
            "set-option",
            "-w",
            "-t",
            &record.window,
            OPTION,
            &serde_json::to_string(&record)?
        ]),
        queue(&[
            "set-option",
            "-w",
            "-t",
            &record.window,
            "remain-on-exit",
            "off"
        ]),
        queue(&["wait-for", "-S", &channel])
    );
    ensure!(
        public
            .call(&["if-shell", "-F", "-t", &record.pane, &condition, &install])?
            .trim()
            == "projection-ready",
        "Projection release uncertain; do not replay"
    );
    let target = format!("{}:{}.{}", record.session, record.window, record.pane);
    if client.is_some() {
        let switched = navigate(public, client, &target);
        public.call(&["set-option", "-gu", PENDING])?;
        // A failed switch must not leave a tab leased by the still-live chooser.
        let mut record = record;
        record.awaiting_attach = false;
        public.call(&[
            "set-option",
            "-w",
            "-t",
            &record.window,
            OPTION,
            &serde_json::to_string(&record)?,
        ])?;
        reconcile_locked(public)?;
        switched
    } else {
        public.call(&["set-option", "-gu", PENDING])?;
        drop(_lock);
        let attached = navigate(public, None, &target);
        let _lock = crate::managed::lock()?;
        // Detach hooks usually already cleaned this tab. Failed attachment is
        // reconciled here while the exact creator is still alive.
        for mut current in records(public)? {
            if current.owner == record.owner {
                current.awaiting_attach = false;
                public.call(&[
                    "set-option",
                    "-w",
                    "-t",
                    &current.window,
                    OPTION,
                    &serde_json::to_string(&current)?,
                ])?;
            }
        }
        reconcile_locked(public)?;
        attached
    }
}
