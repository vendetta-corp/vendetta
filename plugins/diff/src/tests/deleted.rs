//! Changes of deleted chats: which close as the chat goes, which wait for the
//! owner, and the owner's one action over them.
use super::*;

const OTHER: &str = "vendetta:conversation:v1/6:claude/36:00000002-aaaa-bbbb-cccc-dddddddddddd";

fn receipt(key: &str, state: &str) -> Value {
    json!({"id": format!("{key}-{state}"), "provider": "claude", "conversation_key": key,
        "process_key": "p1", "topics": [], "state": state, "process_exited": true})
}

/// Main, and a branch of one commit for each name.
fn repo(root: &Path, branches: &[&str]) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    commit(&repo, "a.txt", "one\n", "Start");
    for branch in branches {
        git(&repo, &["checkout", "-q", "-b", branch, "main"]);
        commit(&repo, &format!("{branch}.txt"), "x\n", branch);
    }
    git(&repo, &["checkout", "-q", "main"]);
    repo
}

impl Rig {
    /// `key`'s change on `branch`, its id.
    fn change(&mut self, repo: &Path, key: &str, branch: &str) -> String {
        let me = Caller {
            conversation_key: Some(key.into()),
            ..caller(repo)
        };
        let args = json!({"title": format!("On {branch}"), "branch": branch});
        let opened = self.plugin.command("open", &args, &me).unwrap();
        opened["id"].as_str().unwrap().to_owned()
    }

    fn journal(&self, requests: &[Value]) {
        self.worker.lock().unwrap().deletions = Some(requests.to_vec());
    }

    /// The worker says its deletions changed; the plugin's next turn.
    fn deletions(&mut self) {
        self.plugin.deletions_stale = true;
        self.plugin.read_context().unwrap();
        self.plugin.chats_deleted();
        self.plugin.publish().unwrap();
    }

    /// A plugin that read the journal before anything was deleted.
    fn followed(temp: tempfile::TempDir) -> Self {
        let mut rig = rig(temp);
        rig.journal(&[]);
        rig.deletions();
        rig
    }

    /// The plugin ends and starts again, over the same state, on a worker
    /// whose journal holds `requests` by then.
    fn restarted(self, requests: Option<&[Value]>) -> Self {
        let mut rig = rig(self._temp);
        rig.worker.lock().unwrap().deletions = requests.map(<[Value]>::to_vec);
        rig.plugin.read_context().unwrap();
        rig.plugin.recheck();
        rig.plugin.chats_deleted();
        rig.plugin.publish().unwrap();
        rig
    }

    fn state(&self, id: &str) -> &'static str {
        self.plugin.store.changes[id].state.word()
    }

    /// Answers a tap on the button of the Changes page that closes them.
    fn tap(&mut self, choice: usize, owner: bool) -> Value {
        let (_, button) = self.close_button().expect("a button to close them");
        self.send(&button["ask"]["choices"][choice]["on"], owner)
    }

    fn send(&mut self, on: &Value, owner: bool) -> Value {
        self.worker.lock().unwrap().taken = json!({"page": "changes", "node": "close",
            "action": on["action"], "args": on["args"], "context": {}, "caller": {"owner": owner}});
        self.plugin.answer(1);
        self.plugin.publish().unwrap();
        self.worker.lock().unwrap().replied.clone()
    }

    fn close_button(&self) -> Option<(String, Value)> {
        let page = self.page("changes");
        let (key, node) = nodes(&page).iter().find(|(k, _)| k.starts_with("close:"))?;
        Some((key.clone(), node.clone()))
    }
}

#[test]
fn a_deleted_chat_s_changes_close_only_where_the_branch_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(
        temp.path(),
        &["gone", "there", "elsewhere", "pushed", "merged", "other"],
    );
    let mut rig = Rig::followed(temp);
    let [gone, there, elsewhere, pushed, merged] =
        ["gone", "there", "elsewhere", "pushed", "merged"].map(|b| rig.change(&repo, KEY, b));
    let others = rig.change(&repo, OTHER, "other");
    let mut ranged = caller(&repo);
    ranged.conversation_key = Some(KEY.into());
    let range = rig
        .plugin
        .command(
            "open",
            &json!({"title": "Range", "range": "main..there"}),
            &ranged,
        )
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // One branch is checked out in another work tree, one is only on origin.
    let tree = rig.root.join("tree");
    git(
        &repo,
        &["worktree", "add", "-q", tree.to_str().unwrap(), "elsewhere"],
    );
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/pushed", "pushed"],
    );
    git(&repo, &["merge", "-q", "--no-ff", "-m", "Merge", "merged"]);
    git(
        &repo,
        &["branch", "-q", "-D", "gone", "pushed", "merged", "other"],
    );
    let refs = git(&repo, &["for-each-ref"]);

    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();

    assert_eq!(rig.state(&gone), "closed");
    for open in [&there, &elsewhere, &pushed, &range, &others] {
        assert_eq!(
            rig.state(open),
            "open",
            "{}",
            rig.plugin.store.changes[open].title
        );
    }
    assert_eq!(
        rig.state(&merged),
        "merged",
        "merged just before its branch went"
    );
    assert!(!rig.plugin.store.changes[&pushed].branch_gone);
    // Nothing of the repo went, and the closed change still opens.
    assert_eq!(git(&repo, &["for-each-ref"]), refs);
    assert!(tree.join("elsewhere.txt").exists());
    let page = rig.open(&format!("change-{gone}"));
    assert_eq!(kind(&page, "diff_file").len(), 1);

    // Its branch goes later: the chat's deletion was acted on once.
    git(&repo, &["branch", "-q", "-D", "there"]);
    rig.plugin.refresh_repo(&repo.join(".git")).unwrap();
    rig.journal(&[receipt(KEY, "deleted"), receipt("another", "deleted")]);
    rig.deletions();
    assert_eq!(rig.state(&there), "open");
    assert!(rig.plugin.store.changes[&there].branch_gone);
}

#[test]
fn a_change_whose_commits_another_branch_still_holds_is_not_gone() {
    let temp = tempfile::tempdir().unwrap();
    let names = ["renamed", "forked", "under", "landed", "gone"];
    let repo = repo(temp.path(), &names);
    let mut rig = Rig::followed(temp);
    let [renamed, forked, under, landed, gone] = names.map(|b| rig.change(&repo, KEY, b));
    git(&repo, &["branch", "-q", "-m", "renamed", "other-name"]);
    git(&repo, &["update-ref", "refs/remotes/fork/theirs", "forked"]);
    git(&repo, &["checkout", "-q", "-b", "stacked", "under"]);
    commit(&repo, "stacked.txt", "x\n", "On top");
    git(&repo, &["checkout", "-q", "main"]);
    // On `origin`'s base, which the repo's own is behind.
    git(&repo, &["update-ref", "refs/remotes/origin/main", "landed"]);
    git(
        &repo,
        &["branch", "-q", "-D", "forked", "under", "landed", "gone"],
    );

    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    assert_eq!(
        [&renamed, &forked, &under, &landed, &gone].map(|id| rig.state(id)),
        ["open", "open", "open", "merged", "closed"]
    );
    // The owner's action counts them the same.
    let (_, button) = rig.close_button().unwrap();
    let text = button["ask"]["text"].as_str().unwrap();
    assert!(
        text.starts_with("Branch still there, or not known: 3 changes"),
        "{text}"
    );
}

#[test]
fn every_choice_reads_the_branches_again_before_it_closes() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["back", "there"]);
    let mut rig = rig(temp);
    let back = rig.change(&repo, KEY, "back");
    let there = rig.change(&repo, KEY, "there");
    let tip = git(&repo, &["rev-parse", "back"]);
    git(&repo, &["branch", "-q", "-D", "back"]);
    let mut rig = rig.restarted(Some(&[receipt(KEY, "deleted")]));
    let refused = |rig: &mut Rig| {
        let (key, _) = rig.close_button().unwrap();
        let refused = rig.tap(0, true);
        let error = refused["error"].as_str().unwrap_or_default();
        assert!(error.contains("look again"), "{refused}");
        assert_ne!(rig.close_button().unwrap().0, key, "the page says so too");
    };
    // Restored since the page was drawn, beside one that is there.
    git(&repo, &["branch", "-q", "back", &tip]);
    refused(&mut rig);
    assert_eq!(rig.state(&back), "open");

    // Every one listed was gone, so all are to close; one came back on a remote.
    git(&repo, &["branch", "-q", "-D", "back", "there"]);
    rig.plugin.refresh_repo(&repo.join(".git")).unwrap();
    rig.plugin.publish().unwrap();
    let (_, button) = rig.close_button().unwrap();
    assert_eq!(button["ask"]["text"], "Branch gone: 2 changes.");
    git(&repo, &["update-ref", "refs/remotes/fork/back", &tip]);
    refused(&mut rig);
    assert_eq!([&back, &there].map(|id| rig.state(id)), ["open", "open"]);
}

#[test]
fn a_verdict_of_a_live_chat_says_nothing_of_a_deleted_one() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["work"]);
    let common = repo.join(".git");
    let mut rig = Rig::followed(temp);
    let id = rig.change(&repo, KEY, "work");
    git(&repo, &["branch", "-q", "-m", "work", "renamed"]);
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    let held = |rig: &mut Rig, when: &str| {
        let (_, button) = rig.close_button().unwrap();
        let text = button["ask"]["text"].as_str().unwrap();
        assert!(text.starts_with("Branch still there"), "{when}: {text}");
        assert!(!rig.plugin.store.changes[&id].branch_gone, "{when}");
    };
    held(&mut rig, "deleted");

    // It runs again: its repo is read again, and its branch shows as the repo has it.
    rig.set_agent(agent(0, "idle"));
    rig.plugin.read_context().unwrap();
    rig.plugin.resume_repo(&common).unwrap();
    assert!(rig.plugin.store.changes[&id].branch_gone);
    // It ends: no ref moved since, and yet that is not what is said of it now.
    rig.worker.lock().unwrap().agents.clear();
    rig.deletions();
    held(&mut rig, "ended again");
    rig.plugin.resume_repo(&common).unwrap();
    rig.plugin.publish().unwrap();
    held(&mut rig, "read again");
    // Read once for each time it changed, not at every turn.
    rig.deletions();
    assert!(rig.plugin.unfinished.is_empty());

    // A start whose journal cannot be read shows it as a live chat's, until it can.
    let mut rig = rig.restarted(None);
    assert!(rig.plugin.store.changes[&id].branch_gone);
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    held(&mut rig, "the journal read late");
    assert!(rig.plugin.unfinished.contains_key(&common));
    rig.plugin.resume_repo(&common).unwrap();
    rig.plugin.publish().unwrap();
    held(&mut rig, "and its repo again");
    assert_eq!(rig.state(&id), "open");
}

#[test]
fn a_repo_that_does_not_answer_closes_nothing_and_says_so_in_time() {
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["gone"]);
    let mut rig = rig(temp);
    let id = rig.change(&repo, KEY, "gone");
    git(&repo, &["branch", "-q", "-D", "gone"]);
    let mut rig = rig.restarted(Some(&[receipt(KEY, "deleted")]));
    // Git waits for ever on a pipe nobody writes to.
    let packed = repo.join(".git/packed-refs");
    let path = std::ffi::CString::new(packed.as_os_str().as_bytes()).unwrap();
    // SAFETY: a live NUL-terminated path, which mkfifo does not keep.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    // What reads the repo for the fetch, found by the path it was given.
    let reads = format!("upload-pack {}", repo.join(".git").display());
    let running = || {
        let mut ps = std::process::Command::new("ps");
        let listed = ps.args(["-axww", "-o", "args="]).output().unwrap();
        String::from_utf8_lossy(&listed.stdout).contains(&reads)
    };
    // On a busy computer a look may end before that starts: then it gets longer.
    let mut look = Duration::from_millis(300);
    let (refused, took) = loop {
        rig.plugin.look = look;
        let ended = std::sync::atomic::AtomicBool::new(false);
        let (read, refused, took) = std::thread::scope(|scope| {
            let seen = scope.spawn(|| {
                let mut seen = false;
                while !seen && !ended.load(std::sync::atomic::Ordering::Acquire) {
                    seen = running();
                }
                seen
            });
            let started = Instant::now();
            let refused = rig.tap(0, true);
            let took = started.elapsed();
            ended.store(true, std::sync::atomic::Ordering::Release);
            (seen.join().unwrap(), refused, took)
        });
        if read {
            break (refused, took);
        }
        look *= 2;
        assert!(look < crate::git::LIMIT / 4, "nothing ever read the repo");
    };
    let asked = Instant::now();
    let mut left = running();
    while left && asked.elapsed() < Duration::from_secs(5) {
        left = running();
    }
    // One left there finds the pipe open, then gone, and ends: no failure leaves it.
    let mut both = std::fs::OpenOptions::new();
    let opened = both.read(true).write(true).open(&packed).unwrap();
    std::fs::remove_file(&packed).unwrap();
    drop(opened);
    assert!(!left, "the git that read the repo outlived its fetch");
    let error = refused["error"].as_str().unwrap_or_default();
    assert!(error.contains("nothing was closed"), "{refused}");
    assert!(took < crate::git::LIMIT / 2, "{took:?}");
    assert_eq!(rig.state(&id), "open");
    // The main loop reads it, and then it closes.
    let common = repo.join(".git");
    assert!(rig.plugin.unfinished.contains_key(&common));
    rig.plugin.resume_repo(&common).unwrap();
    rig.plugin.look = crate::LOOK;
    assert!(rig.tap(0, true).get("error").is_none());
    assert_eq!(rig.state(&id), "closed");
}

#[test]
fn a_call_the_worker_gave_up_on_does_not_end_the_plugin() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["there"]);
    let mut rig = rig(temp);
    rig.change(&repo, KEY, "there");
    let mut said = Vec::new();
    for late in ["ui_take", "ui_reply"] {
        rig.worker.lock().unwrap().gave_up = late;
        assert!(!rig.plugin.answer(1), "nothing was done");
        said.push(rig.plugin.said.len());
    }
    assert_eq!(said, [1, 1], "each is said, and cleared once it works");
    rig.worker.lock().unwrap().gave_up = "";
    rig.plugin.publish().unwrap();
}

#[test]
fn work_on_origin_s_base_is_merged_however_it_landed() {
    let temp = tempfile::tempdir().unwrap();
    let names = ["squashed", "picked", "partly"];
    let repo = repo(temp.path(), &names);
    // Two commits each: one squashed alone is the same patch, which is a rebase.
    for branch in ["squashed", "partly"] {
        git(&repo, &["checkout", "-q", branch]);
        commit(&repo, &format!("{branch}2.txt"), "x\n", "More");
    }
    let mut rig = Rig::followed(temp);
    let ids = names.map(|branch| rig.change(&repo, KEY, branch));
    // Landed on the forge and fetched; the repo's own main is behind.
    git(&repo, &["checkout", "-q", "-b", "forge", "main"]);
    git(&repo, &["merge", "-q", "--squash", "squashed"]);
    git(&repo, &["commit", "-q", "-m", "Squashed (#1)"]);
    git(&repo, &["cherry-pick", "picked"]);
    git(&repo, &["cherry-pick", "partly~1"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "forge"]);
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["branch", "-q", "-D", "forge"]);
    git(&repo, &["branch", "-q", "-D", names[0], names[1], names[2]]);

    let states = |rig: &Rig| ids.each_ref().map(|id| rig.state(id));
    // A chat that is there shows its base as the repo has it.
    rig.plugin.refresh_repo(&repo.join(".git")).unwrap();
    assert_eq!(states(&rig), ["open", "open", "open"]);
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    assert_eq!(states(&rig), ["merged", "merged", "closed"]);
    let how = |id: &String| rig.plugin.store.changes[id].merged.clone().unwrap().how;
    assert_eq!(
        ids.each_ref().map(how),
        ["squashed", "rebased", "partial"].map(String::from)
    );
}

#[test]
fn a_branch_reset_to_its_base_is_judged_by_the_work_it_had() {
    let temp = tempfile::tempdir().unwrap();
    let names = ["dropped", "landed", "kept"];
    let repo = repo(temp.path(), &names);
    let mut rig = Rig::followed(temp);
    let ids = names.map(|branch| rig.change(&repo, KEY, branch));
    let common = repo.join(".git");
    git(&repo, &["branch", "-q", "saved", "kept"]);
    git(&repo, &["merge", "-q", "--no-ff", "-m", "Merge", "landed"]);
    for branch in names {
        git(&repo, &["branch", "-q", "-f", branch, "main"]);
    }
    rig.plugin.refresh_repo(&common).unwrap();
    git(&repo, &["branch", "-q", "-D", names[0], names[1], names[2]]);
    rig.plugin.refresh_repo(&common).unwrap();
    // While its chat is there, a change shows its latest revision, which has nothing.
    for id in &ids {
        let change = &rig.plugin.store.changes[id];
        assert_eq!(change.latest().unwrap().commit_count(), 0);
        assert_eq!((change.state, change.branch_gone), (State::Open, true));
        assert_eq!(change.merged, None);
    }
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    assert_eq!(
        ids.each_ref().map(|id| rig.state(id)),
        ["closed", "merged", "open"]
    );
    let landed = rig.plugin.store.changes[&ids[1]].merged.clone().unwrap();
    assert_eq!((landed.how.as_str(), landed.landed), ("ancestor", 1));
}

#[test]
fn a_chat_that_only_ended_or_whose_deletion_was_not_carried_out_keeps_its_changes_open() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["work"]);
    let mut rig = Rig::followed(temp);
    rig.set_agent(agent(0, "idle"));
    rig.plugin.read_context().unwrap();
    let id = rig.change(&repo, KEY, "work");
    git(&repo, &["branch", "-q", "-D", "work"]);
    // Exited, archived, or its worker out of reach: gone from every list.
    rig.worker.lock().unwrap().agents.clear();
    rig.deletions();
    assert_eq!(rig.state(&id), "open");
    rig.journal(&[receipt(KEY, "prepared"), receipt(KEY, "blocked")]);
    rig.deletions();
    assert_eq!(rig.state(&id), "open");
    // Deleted, but still listed as running: only once it is not.
    rig.set_agent(agent(0, "idle"));
    rig.journal(&[
        receipt(KEY, "prepared"),
        receipt(KEY, "blocked"),
        receipt(KEY, "ready"),
    ]);
    rig.deletions();
    assert_eq!(rig.state(&id), "open");
    rig.worker.lock().unwrap().agents.clear();
    rig.plugin.read_context().unwrap();
    assert!(rig.plugin.chats_deleted());
    assert_eq!(rig.state(&id), "closed");
}

#[test]
fn a_chat_deleted_while_the_plugin_was_stopped_is_caught_up_when_it_starts() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["gone", "there"]);
    let mut rig = Rig::followed(temp);
    let gone = rig.change(&repo, KEY, "gone");
    let there = rig.change(&repo, KEY, "there");
    git(&repo, &["branch", "-q", "-D", "gone"]);
    // The journal cannot be read at first: nothing closes until it can.
    let mut rig = rig.restarted(None);
    assert_eq!(rig.state(&gone), "open");
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    assert_eq!((rig.state(&gone), rig.state(&there)), ("closed", "open"));
}

#[test]
fn the_first_start_closes_nothing_deleted_before_it() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["old", "new"]);
    let mut rig = rig(temp);
    let old = rig.change(&repo, KEY, "old");
    let new = rig.change(&repo, OTHER, "new");
    git(&repo, &["branch", "-q", "-D", "old", "new"]);
    // The first start whose journal cannot be read is not the first read.
    rig = rig.restarted(None);
    assert!(!rig.plugin.store.deletions_read);
    let rig = rig.restarted(Some(&[receipt(KEY, "deleted")]));
    assert_eq!((rig.state(&old), rig.state(&new)), ("open", "open"));
    // Nor does any later start, or another chat's deletion.
    let rig = rig.restarted(Some(&[receipt(KEY, "deleted"), receipt(OTHER, "deleted")]));
    assert_eq!((rig.state(&old), rig.state(&new)), ("open", "closed"));
}

#[test]
fn a_repo_that_cannot_be_read_keeps_its_changes_open_until_it_can() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["gone"]);
    let mut rig = Rig::followed(temp);
    let id = rig.change(&repo, KEY, "gone");
    git(&repo, &["branch", "-q", "-D", "gone"]);
    let away = rig.root.join("away");
    std::fs::rename(&repo, &away).unwrap();
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    assert_eq!(rig.state(&id), "open");
    std::fs::rename(&away, &repo).unwrap();
    rig.journal(&[receipt(KEY, "deleted"), receipt(OTHER, "deleted")]);
    rig.deletions();
    assert_eq!(rig.state(&id), "closed");
}

#[test]
fn a_change_not_known_merged_stays_open_until_it_is() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["landed", "gone"]);
    let mut rig = Rig::followed(temp);
    let [landed, gone] = ["landed", "gone"].map(|b| rig.change(&repo, KEY, b));
    git(&repo, &["merge", "-q", "--squash", "landed"]);
    git(&repo, &["commit", "-q", "-m", "Landed, squashed"]);
    git(&repo, &["branch", "-q", "-D", "landed", "gone"]);
    git(&repo, &["branch", "-q", "-m", "main", "trunk"]);

    let mut journal = vec![receipt(KEY, "deleted")];
    rig.journal(&journal);
    rig.deletions();
    let states = |rig: &Rig| [&landed, &gone].map(|id| rig.state(id));
    assert_eq!(states(&rig), ["open", "open"]);
    // Put off: other deletions do not try it again.
    let waits = |rig: &Rig| [&landed, &gone].map(|id| rig.plugin.store.changes[id].wait.clone());
    let first = waits(&rig);
    assert!(first.iter().all(Option::is_some));
    journal.push(receipt(OTHER, "deleted"));
    rig.journal(&journal);
    rig.deletions();
    assert_eq!(waits(&rig), first);
    // Once its time has come it is, and waits longer.
    for id in [&landed, &gone] {
        let change = rig.plugin.store.changes.get_mut(id).unwrap();
        change.wait.as_mut().unwrap().until_ms = 0;
    }
    rig.deletions();
    assert!(waits(&rig).iter().all(|wait| *wait > first[0]));
    assert_eq!(states(&rig), ["open", "open"]);

    // The base is back: its refs moved, so each is read again, then judged.
    git(&repo, &["branch", "-q", "-m", "trunk", "main"]);
    rig.plugin.refresh_repo(&repo.join(".git")).unwrap();
    assert_eq!(states(&rig), ["merged", "open"]);
    rig.deletions();
    assert_eq!(states(&rig), ["merged", "closed"]);
}

#[test]
fn a_deleted_chat_run_again_keeps_the_changes_it_opens_then() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["again"]);
    let mut rig = Rig::followed(temp);
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    rig.set_agent(agent(0, "idle"));
    rig.plugin.read_context().unwrap();
    let id = rig.change(&repo, KEY, "again");
    git(&repo, &["branch", "-q", "-D", "again"]);
    rig.worker.lock().unwrap().agents.clear();
    rig.deletions();
    assert_eq!(rig.state(&id), "open");
}

#[test]
fn a_long_pass_over_deleted_chats_changes_goes_on_next_turn() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["one", "two"]);
    let mut rig = Rig::followed(temp);
    let ids = ["one", "two"].map(|branch| rig.change(&repo, KEY, branch));
    git(&repo, &["branch", "-q", "-D", "one", "two"]);
    rig.plugin.pass = Duration::ZERO;
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    let closed = |rig: &Rig| ids.iter().filter(|id| rig.state(id) == "closed").count();
    assert_eq!((closed(&rig), rig.plugin.deleting), (1, true));
    assert!(rig.plugin.chats_deleted());
    assert_eq!((closed(&rig), rig.plugin.deleting), (2, false));
}

#[test]
fn the_owner_closes_the_open_changes_of_deleted_chats_together() {
    let temp = tempfile::tempdir().unwrap();
    let repo = repo(temp.path(), &["gone1", "gone2", "there", "mine"]);
    let mut rig = rig(temp);
    let [gone1, gone2, there] = ["gone1", "gone2", "there"].map(|b| rig.change(&repo, KEY, b));
    let mine = rig.change(&repo, OTHER, "mine");
    git(&repo, &["branch", "-q", "-D", "gone1", "gone2", "mine"]);
    let mut rig = rig.restarted(Some(&[]));
    assert!(rig.close_button().is_none());
    let page = rig.page("changes");
    assert!(page["nodes"].get("deleted").is_none());
    assert_eq!(
        page["nodes"]["filters"]["facets"].as_array().unwrap().len(),
        3
    );

    let refs = git(&repo, &["for-each-ref"]);
    // Three were open when the plugin first read the journal.
    rig.plugin.store.deletions_read = false;
    rig.journal(&[receipt(KEY, "deleted")]);
    rig.deletions();
    // Each is judged as a deleted chat's before the page is built.
    rig.plugin.resume_repo(&repo.join(".git")).unwrap();
    rig.plugin.publish().unwrap();
    let page = rig.page("changes");
    // A button lists them: the filter picks their rows, and the
    // button that closes them.
    assert_eq!(page["nodes"]["top"]["children"][2], "deleted");
    let list = &page["nodes"]["deleted-list"];
    assert_eq!(list["label"], "3 from deleted chats");
    assert_eq!(
        list["on"]["filter"],
        json!({"state": ["open"], "chat": ["gone", "there"], "project": [], "agent": []})
    );
    let shown: BTreeSet<&str> = nodes(&page)
        .iter()
        .filter(|(_, node)| node["kind"] == "row" && node["facets"].get("chat").is_some())
        .map(|(key, _)| key.trim_start_matches("c:"))
        .collect();
    assert_eq!(shown, [&*gone1, &*gone2, &*there].into());
    let (key, button) = rig.close_button().unwrap();
    assert_eq!(
        page["nodes"]["deleted"]["children"],
        json!(["deleted-list", key])
    );
    assert_eq!(button["only"], json!({"chat": ["gone", "there"]}));
    let ask = &button["ask"];
    assert_eq!(
        ask["text"],
        "Branch gone: 2 changes. Branch still there, or not known: 1 change, which may hold work that is not merged."
    );
    let note = ask["note"].as_str().unwrap();
    assert!(
        note.contains("A closed change can't be opened again"),
        "{note}"
    );
    let labels: Vec<&Value> = ask["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["label"])
        .collect();
    assert_eq!(labels, ["Close the 2 with no branch", "Close all 3"]);

    // Nobody but the owner closes any.
    let refused = rig.tap(1, false);
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .starts_with("Only the owner"),
        "{refused}"
    );
    let me = caller(&repo);
    assert!(
        rig.plugin
            .command("close_deleted", &json!({}), &me)
            .is_err()
    );
    assert_eq!(rig.state(&gone1), "open");

    // Only those with no branch; then a tap on the older list closes nothing.
    let stale = ask["choices"][1]["on"].clone();
    assert!(rig.tap(0, true).get("error").is_none());
    assert_eq!(
        [&gone1, &gone2, &there, &mine].map(|id| rig.state(id)),
        ["closed", "closed", "open", "open"]
    );
    let refused = rig.send(&stale, true);
    assert!(
        refused["error"].as_str().unwrap().contains("look again"),
        "{refused}"
    );
    assert_eq!(rig.state(&there), "open");

    // The rest, whose branch and commits stay; its branch opens a new change.
    let (next, button) = rig.close_button().unwrap();
    assert_ne!(next, key);
    assert_eq!(button["ask"]["choices"].as_array().unwrap().len(), 1);
    rig.tap(0, true);
    assert_eq!([&there, &mine].map(|id| rig.state(id)), ["closed", "open"]);
    assert!(rig.close_button().is_none());
    assert_eq!(git(&repo, &["for-each-ref"]), refs);
    let again = rig.change(&repo, OTHER, "there");
    assert_eq!([&again, &there].map(|id| rig.state(id)), ["open", "closed"]);
}
