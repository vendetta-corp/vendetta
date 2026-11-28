use super::*;

const API: &str = "git:https://git.example.dev/o/api";
const SITE: &str = "local:host:abcd";

/// A private state file, as the worker writes them.
fn write(path: &Path, value: &Value) {
    use std::os::unix::fs::PermissionsExt;
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).unwrap();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// Records for `api` (a checkout and a worktree `api-fix`) and `site`.
fn state() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    write(
        &dir.path().join("projects.json"),
        &json!({"projects": [
            {"id": "chats", "name": "Chats", "chats": true},
            {"id": API, "name": "api", "checkouts": [
                {"place": "host", "path": "/p/api"},
                {"place": "host", "path": "/p/wt/api-fix"}]},
            {"id": SITE, "name": "site", "checkouts": [{"place": "host", "path": "/p/site"}]}
        ]}),
    );
    dir
}

fn migrate(dir: &Path, dry_run: bool) -> (usize, String) {
    let mut out = Vec::new();
    let changes = run(dir, dry_run, "T", false, &mut out).unwrap();
    (changes, String::from_utf8(out).unwrap())
}

#[test]
fn app_groups_join_their_record_and_their_chats_follow() {
    let dir = state();
    let notifications = dir.path().join("notifications");
    let app = notifications.join("app-topics.json");
    write(
        &app,
        &json!({
            "groups": {"g1": "api", "g2": "api-fix", "g3": API, "g4": "Chats",
                       "g5": "site", "g6": "notes", "g7": "api\u{e000}ana"},
            "group_names": {"g3": "api"},
            "topics": {
                "t1": {"id": "t1", "name": "api / Old", "group": "g1"},
                "t2": {"id": "t2", "name": "api-fix / Fix", "group": "g2",
                       "launch": {"provider": "omp", "project": "api-fix"}},
                "t3": {"id": "t3", "name": "api / New", "group": "g3"},
                "t4": {"id": "t4", "name": "Chats / Chat", "group": "g4"}
            }
        }),
    );
    let router = notifications.join("messaging-app-native-owner.json");
    write(
        &router,
        &json!({"platform": "app",
            "projects": [
                {"project": "api", "id": "g1", "named": true},
                {"project": "api-fix", "id": "g2", "named": true},
                {"project": API, "name": "api", "id": "g3", "named": true},
                {"project": "Chats", "id": "g4", "named": true},
                {"project": "site", "id": "g5", "named": true},
                {"project": "notes", "id": "g6", "named": true}],
            "topics": [
                {"destination": {"channel": "app", "thread": "t1", "group": "g1"}},
                {"destination": {"channel": "app", "thread": "t2", "group": "g2"}}]}),
    );
    let (changes, said) = migrate(dir.path(), true);
    assert!(changes > 0 && said.contains("Dry run"), "{said}");
    assert!(
        said.contains("1 app groups no record answers to stay keyed by name: notes"),
        "{said}"
    );
    assert!(
        said.contains(
            "g3 by git:https://git.example.dev/o/api (api), its chats joined by g1, g2's"
        ),
        "{said}"
    );
    assert_eq!(
        read(&app)["groups"]["g1"],
        "api",
        "a dry run writes nothing"
    );

    migrate(dir.path(), false);
    let app = read(&app);
    assert_eq!(
        app["groups"],
        json!({"g3": API, "g4": "Chats", "g5": SITE, "g6": "notes", "g7": "api\u{e000}ana"})
    );
    assert_eq!(app["group_names"], json!({"g3": "api", "g5": "site"}));
    assert_eq!(app["topics"]["t1"]["group"], "g3");
    assert_eq!(app["topics"]["t2"]["group"], "g3");
    assert_eq!(app["topics"]["t2"]["launch"]["project"], API);
    assert_eq!(app["topics"]["t4"]["group"], "g4");
    let router = read(&router);
    let keys: Vec<(&str, &str)> = router["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| {
            (
                group["project"].as_str().unwrap(),
                group["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        [(API, "g3"), ("Chats", "g4"), (SITE, "g5"), ("notes", "g6")]
    );
    assert_eq!(router["topics"][0]["destination"]["group"], "g3");
    assert_eq!(router["topics"][1]["destination"]["group"], "g3");
    assert!(
        dir.path()
            .join("recovery/project-groups-migration-T/app-topics.json")
            .exists()
    );
    // A second run changes nothing.
    assert_eq!(migrate(dir.path(), false).0, 0);
}

#[test]
fn a_category_is_rekeyed_only_when_its_record_has_none() {
    let dir = state();
    let discord = dir
        .path()
        .join("notifications/messaging-discord-guild-owner.json");
    write(
        &discord,
        &json!({"platform": "discord", "projects": [
            {"project": "api-fix", "id": "c2", "named": true},
            {"project": "api", "id": "c1", "named": true},
            {"project": SITE, "name": "site", "id": "c3", "named": true},
            {"project": "site", "id": "c4", "named": true}]}),
    );
    let (_, said) = migrate(dir.path(), false);
    let projects = read(&discord)["projects"].clone();
    assert_eq!(
        projects[1],
        json!({"project": API, "name": "api", "id": "c1", "named": false})
    );
    // The worktree's category and site's old one stay: their records have one.
    assert_eq!(projects[0]["project"], "api-fix");
    assert_eq!(projects[3]["project"], "site");
    assert!(
        said.contains("api-fix's category is left as it is"),
        "{said}"
    );
    assert!(said.contains("site's category is left as it is"), "{said}");
}

#[test]
fn it_refuses_while_the_worker_runs_or_before_records_exist() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut out = Vec::new();
    assert!(run(dir.path(), false, "T", true, &mut out).is_err());
    // A dry run only reads, so it looks while the worker runs.
    assert!(
        run(dir.path(), true, "T", true, &mut out)
            .unwrap_err()
            .to_string()
            .contains("No project records yet")
    );
    let error = run(dir.path(), false, "T", false, &mut out).unwrap_err();
    assert!(
        error.to_string().contains("No project records yet"),
        "{error}"
    );
}
