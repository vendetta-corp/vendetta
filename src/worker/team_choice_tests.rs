//! How a team choice takes the workflows of its project (`agents::harnesses::team_choice`).

use vendetta_agents::agents::harnesses::Choice;

#[test]
fn a_team_choice_takes_the_workflows_of_its_project_under_the_managers() {
    vendetta_projects::above::install();
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("vendetta-workflow.toml"),
        "vendetta_workflow = 1\nname = \"shop\"\n[team]\nfixture = { model = \"m1\", effort = \"high\" }\n",
    )
    .unwrap();
    let workflows: std::collections::BTreeMap<
        String,
        vendetta_base::settings::workflows::Configured,
    > = toml::from_str(&format!(
        "[shop]\npath = \"{}\"\nprojects = [\"shop\"]\n",
        folder.path().display()
    ))
    .unwrap();
    vendetta_projects::workflows::configure(&workflows);
    let none = Choice::default();
    let manager = Choice {
        model: None,
        effort: Some("low".into()),
    };
    // In its project, the workflow's, under the manager's own.
    let chosen = vendetta_agents::agents::harnesses::team_choice(
        "fixture",
        none.clone(),
        Some(&manager),
        Some("shop"),
    );
    assert_eq!(chosen.model.as_deref(), Some("m1"));
    assert_eq!(chosen.effort.as_deref(), Some("low"));
    // Elsewhere, none of it; the create's own wins over all.
    assert_eq!(
        vendetta_agents::agents::harnesses::team_choice(
            "fixture",
            none.clone(),
            None,
            Some("other")
        ),
        none
    );
    let named = Choice {
        model: Some("m2".into()),
        effort: None,
    };
    assert_eq!(
        vendetta_agents::agents::harnesses::team_choice("fixture", named, None, Some("shop"))
            .model
            .as_deref(),
        Some("m2")
    );
    // An effort the model named takes, and one it doesn't: then that model's own.
    vendetta_layers_testing::serve();
    for (model, effort) in [("m2", Some("high")), ("solo", None), ("m2@low", None)] {
        let named = Choice {
            model: Some(model.into()),
            effort: None,
        };
        for manager in [None, Some(&manager)] {
            let effort = effort.map(|effort| manager.map_or(effort, |_| "low"));
            let chosen = vendetta_agents::agents::harnesses::team_choice(
                "fixture",
                named.clone(),
                manager,
                Some("shop"),
            );
            assert_eq!(chosen.model.as_deref(), Some(model));
            assert_eq!(chosen.effort.as_deref(), effort, "{model}");
        }
    }
    vendetta_projects::workflows::configure(&Default::default());
}
