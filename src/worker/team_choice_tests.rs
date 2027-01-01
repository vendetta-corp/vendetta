//! How a team choice takes the workflows of its project (`agents::harnesses::team_choice`).

use vendetta_agents::agents::harnesses::Choice;

/// What an owner's form names starts here, without an effort its model does not take.
#[test]
fn a_choice_named_elsewhere_loses_only_what_does_not_start_here() {
    vendetta_layers_testing::serve();
    vendetta_projects::above::install();
    let choice = |model: Option<&str>, effort: Option<&str>| Choice {
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
    };
    for (model, effort, fits) in [
        (Some("m1"), Some("high"), Some("high")),
        (Some("solo"), Some("high"), None),
        (Some("m2@low"), Some("high"), None),
        (None, Some("high"), Some("high")),
    ] {
        assert_eq!(
            vendetta_agents::agents::harnesses::fitting("fixture", choice(model, effort)),
            choice(model, fits)
        );
    }
}

#[test]
fn a_team_choice_takes_the_workflows_of_its_project_under_the_managers() {
    vendetta_layers_testing::serve();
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
        std::slice::from_ref(&none),
        Some(&manager),
        Some("shop"),
    );
    assert_eq!(chosen.model.as_deref(), Some("m1"));
    assert_eq!(chosen.effort.as_deref(), Some("low"));
    // Elsewhere, none of it; the create's own wins over all.
    assert_eq!(
        vendetta_agents::agents::harnesses::team_choice(
            "fixture",
            std::slice::from_ref(&none),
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
        vendetta_agents::agents::harnesses::team_choice("fixture", &[named], None, Some("shop"))
            .model
            .as_deref(),
        Some("m2")
    );
    // An effort the model named takes, and one it doesn't: then that model's own.
    for (model, effort) in [("m2", Some("high")), ("solo", None), ("m2@low", None)] {
        let named = Choice {
            model: Some(model.into()),
            effort: None,
        };
        for manager in [None, Some(&manager)] {
            let effort = effort.map(|effort| manager.map_or(effort, |_| "low"));
            let chosen = vendetta_agents::agents::harnesses::team_choice(
                "fixture",
                std::slice::from_ref(&named),
                manager,
                Some("shop"),
            );
            assert_eq!(chosen.model.as_deref(), Some(model));
            assert_eq!(chosen.effort.as_deref(), effort, "{model}");
        }
    }
    // What each layer names, the create's first, and what starts.
    for (layers, starts) in [
        // An effort from above holds over the one an inherited model names.
        (
            [(None, Some("high")), (None, None), (Some("m2@low"), None)],
            (Some("m2"), Some("high")),
        ),
        (
            [(None, None), (None, Some("high")), (Some("m2@low"), None)],
            (Some("m2"), Some("high")),
        ),
        // A role's goes where the team's model takes none; the create's own stays, to be refused.
        (
            [(None, None), (None, Some("high")), (Some("solo"), None)],
            (Some("solo"), None),
        ),
        (
            [(None, Some("high")), (None, None), (Some("solo"), None)],
            (Some("solo"), Some("high")),
        ),
    ] {
        let choice = |(model, effort): (Option<&str>, Option<&str>)| Choice {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        };
        let layers = layers.map(choice);
        assert_eq!(
            vendetta_agents::agents::harnesses::joined("fixture", &layers),
            choice(starts),
            "{layers:?}"
        );
    }
    vendetta_projects::workflows::configure(&Default::default());
}
