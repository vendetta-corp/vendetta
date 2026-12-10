//! How a team choice takes the workflows of its project (`agents::harnesses::team_choice`).

use crate::agents::harnesses::Choice;

#[test]
fn a_team_choice_takes_the_workflows_of_its_project_under_the_managers() {
    vendetta_projects::above::install();
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("vendetta-workflow.toml"),
        "vendetta_workflow = 1\nname = \"shop\"\n[team]\nfixture = { model = \"m1\", effort = \"high\" }\n",
    )
    .unwrap();
    let workflows: std::collections::BTreeMap<String, crate::workflows::Configured> =
        toml::from_str(&format!(
            "[shop]\npath = \"{}\"\nprojects = [\"shop\"]\n",
            folder.path().display()
        ))
        .unwrap();
    crate::workflows::configure(&workflows);
    let none = Choice::default();
    let manager = Choice {
        model: None,
        effort: Some("low".into()),
    };
    // In its project, the workflow's, under the manager's own.
    let chosen = crate::agents::harnesses::team_choice(
        "fixture",
        none.clone(),
        Some(&manager),
        Some("shop"),
    );
    assert_eq!(chosen.model.as_deref(), Some("m1"));
    assert_eq!(chosen.effort.as_deref(), Some("low"));
    // Elsewhere, none of it; the create's own wins over all.
    assert_eq!(
        crate::agents::harnesses::team_choice("fixture", none.clone(), None, Some("other")),
        none
    );
    let named = Choice {
        model: Some("m2".into()),
        effort: None,
    };
    assert_eq!(
        crate::agents::harnesses::team_choice("fixture", named, None, Some("shop"))
            .model
            .as_deref(),
        Some("m2")
    );
    crate::workflows::configure(&Default::default());
}
