//! Projects as records (docs/protocol.md, "Projects"). Until the worker
//! keeps them, it lists none and knows no id.

use super::*;
use vendetta_protocol::rpc::projects::{ListProjects, ProjectSet, Projects, refusals};

pub(super) const METHODS: &[Method] = &[
    ("list_projects", list_projects),
    ("project_set", project_set),
];

fn list_projects(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: ListProjects = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(Projects::default())?)
}

fn project_set(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: ProjectSet = serde_json::from_value(arguments)?;
    bail!("{}: no project has the id {}", refusals::UNKNOWN, args.id)
}

/// A launch by record or place, refused while the worker keeps no records.
pub(super) fn refuse_unplaced(args: &vendetta_protocol::rpc::launch::CreateAgent) -> Result<()> {
    use vendetta_protocol::rpc::projects::HOST;
    ensure!(
        args.project_id.is_empty(),
        "{}: no project has the id {}",
        refusals::UNKNOWN,
        args.project_id
    );
    if let Some(place) = args.place.as_deref().filter(|place| *place != HOST) {
        bail!("{}: no place is named {place}", refusals::PLACE_UNKNOWN);
    }
    ensure!(
        args.subdir.is_none(),
        "subdir is for a launch by project_id"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::launch::CreateAgent;

    #[test]
    fn a_launch_by_record_or_place_is_refused_until_records_exist() {
        assert!(refuse_unplaced(&CreateAgent::default()).is_ok());
        let host = CreateAgent {
            place: Some("host".into()),
            ..CreateAgent::default()
        };
        assert!(refuse_unplaced(&host).is_ok());
        for (args, code) in [
            (
                CreateAgent {
                    project_id: "git:https://git.example.dev/o/r".into(),
                    ..CreateAgent::default()
                },
                refusals::UNKNOWN,
            ),
            (
                CreateAgent {
                    place: Some("lab".into()),
                    ..CreateAgent::default()
                },
                refusals::PLACE_UNKNOWN,
            ),
        ] {
            let error = refuse_unplaced(&args).unwrap_err().to_string();
            assert!(error.starts_with(code), "{error}");
        }
        let subdir = CreateAgent {
            subdir: Some("src".into()),
            ..CreateAgent::default()
        };
        assert!(refuse_unplaced(&subdir).is_err());
    }
}
