import XCTest

@testable import VendettaKit

final class NewAgentTests: XCTestCase {
    let projects = [
        ProjectSession(name: "shop", cwd: "/home/me/work/shop"),
        ProjectSession(name: "dot", cwd: "/home/me/dot"),
        ProjectSession(name: "vendetta-wt", cwd: "/home/me/projects/vendetta-wt"),
        ProjectSession(name: "peak-coach", cwd: "/home/me/projects/coach"),
        ProjectSession(name: "Vendetta", cwd: "/Users/me/projects/vendetta"),
    ]

    /// Without a query the server's order stays: most recently used first.
    func testProjectsKeepTheServersOrder() {
        XCTAssertEqual(ProjectSession.search(projects, ""), projects)
        XCTAssertEqual(ProjectSession.search(projects, "  "), projects)
        XCTAssertEqual(
            ProjectSession.list(["sessions": [["name": "zeta", "cwd": "/z"], ["name": "alpha", "cwd": "/a"]]]).map(\.name),
            ["zeta", "alpha"])
    }

    /// Names starting with the query lead, then names containing it, then
    /// folders containing it; each keeps the server's order.
    func testProjectsMatchNamesFirstThenFolders() {
        XCTAssertEqual(ProjectSession.search(projects, "VEN").map(\.name), ["vendetta-wt", "Vendetta"])
        XCTAssertEqual(ProjectSession.search(projects, "t").map(\.name), ["dot", "vendetta-wt", "Vendetta", "peak-coach"])
        XCTAssertEqual(ProjectSession.search(projects, "dett").map(\.name), ["vendetta-wt", "Vendetta"])
        XCTAssertEqual(ProjectSession.search(projects, "S").map(\.name), ["shop", "vendetta-wt", "peak-coach", "Vendetta"])
        XCTAssertEqual(ProjectSession.search(projects, "coach").map(\.name), ["peak-coach"])
        XCTAssertEqual(ProjectSession.search(projects, "work").map(\.name), ["shop"])
        XCTAssertEqual(ProjectSession.search(projects, "projects/").map(\.name), ["vendetta-wt", "peak-coach", "Vendetta"])
        XCTAssertEqual(ProjectSession.search(projects, "péak").map(\.name), ["peak-coach"])
        XCTAssertEqual(ProjectSession.search(projects, "nothing"), [])
        // The home folder is ~, so its name matches no project.
        XCTAssertEqual(ProjectSession.search(projects, "home"), [])
        XCTAssertEqual(projects[0].shortPath, "~/work/shop")
        XCTAssertEqual(projects[4].shortPath, "~/projects/vendetta")
        XCTAssertEqual(ProjectSession(name: "root", cwd: "/srv/home/x").shortPath, "/srv/home/x")
    }

    static let harnessList: JSON = [
        ["id": "claude", "name": "Claude", "capabilities": ["launch", "changes_model_live"], "efforts": ["low", "high", "max"], "launchable": true, "running": true],
        ["id": "codex", "name": "Codex", "capabilities": ["launch"], "efforts": ["low", "high", "xhigh"], "launchable": true, "running": true],
        ["id": "opencode", "name": "OpenCode", "capabilities": ["launch"], "efforts": [], "launchable": true, "running": true],
        ["name": "No id"],
    ]

    let options = LaunchOptions([
        "default_provider": "claude",
        "ephemeral_after_ms": 1_800_000,
        "providers": [
            ["provider": "claude", "models": [["id": "opus", "name": "Opus (latest)"], ["id": "claude-sonnet-5-5", "name": "Sonnet 5.5"]], "team": ["effort": "high"]],
            ["provider": "codex", "models": [], "team": [:]],
            ["provider": "opencode", "models": [["id": "claude-sonnet-5-5", "name": "claude-sonnet-5-5"]], "team": ["model": "sonnet"]],
            ["provider": "zeta", "models": [], "team": [:]],
        ],
    ], harnesses: harnesses(NewAgentTests.harnessList))!

    /// The default provider's choices stand for "Default".
    func testLaunchOptionsDecodeAndNameTheDefault() {
        XCTAssertEqual(options.defaultProvider, "claude")
        XCTAssertEqual(options.choices(for: "")?.provider, "claude")
        XCTAssertEqual(options.choices(for: "codex")?.efforts, ["low", "high", "xhigh"])
        XCTAssertEqual(options.choices(for: "claude")?.team, WireLaunchChoice(model: nil, effort: "high"))
        XCTAssertNil(options.choices(for: "omp"))
        XCTAssertNil(LaunchOptions(["sessions": []]))
    }

    /// Efforts and live changes are the harness's; a provider no harness has takes neither.
    func testLaunchChoicesFollowTheirHarness() {
        XCTAssertEqual(harnesses(NewAgentTests.harnessList).map(\.id), ["claude", "codex", "opencode"])
        XCTAssertEqual(options.providers.map(\.live), [true, false, false, false])
        XCTAssertEqual(options.choices(for: "zeta")?.efforts, [])
        let changed = options.with(harnesses: [])
        XCTAssertEqual(changed.choices(for: "claude")?.efforts, [])
        XCTAssertEqual(changed.choices(for: "claude")?.live, false)
        XCTAssertEqual(changed.choices(for: "claude")?.models.map(\.id), ["opus", "claude-sonnet-5-5"])
        // A model shows by its name; one it does not suggest, as typed.
        XCTAssertEqual(changed.choices(for: "claude")?.name("claude-sonnet-5-5"), "Sonnet 5.5")
        XCTAssertEqual(changed.choices(for: "claude")?.name("claude-haiku-4-5"), "claude-haiku-4-5")
        XCTAssertEqual(
            AgentChoice.summary(WireAgentChoiceChange(model: "claude-sonnet-5-5", effort: nil, queued: false, saved: true), choices: changed.choices(for: "claude")),
            "Now on Sonnet 5.5")
    }

    /// Names, capabilities, and what each choice offers come from the list; an
    /// id no harness has is named as itself and can do nothing.
    func testHarnessesNameAndOfferWhatTheyDeclare() {
        let list = harnesses([
            ["id": "claude", "name": "Claude", "capabilities": ["launch", "transcripts", "machines"], "efforts": [], "launchable": true, "running": true],
            ["id": "codex", "name": "Codex", "capabilities": ["launch", "transcripts"], "efforts": [], "launchable": true, "running": true],
            ["id": "opencode", "name": "OpenCode", "capabilities": ["launch"], "efforts": [], "launchable": true, "running": true],
            ["id": "gemini", "name": "Gemini", "capabilities": ["transcripts", "machines"], "efforts": [], "launchable": false, "running": true],
        ])
        KnownHarnesses.current = list
        defer { KnownHarnesses.current = [] }
        XCTAssertEqual(KnownHarnesses.name("codex"), "Codex")
        XCTAssertEqual(KnownHarnesses.name("pi-agent"), "pi-agent")
        XCTAssertEqual(KnownHarnesses.name(""), "Agent")
        XCTAssertNil(list.harness("pi-agent"))
        XCTAssertFalse(list.has("pi-agent", "launch"))
        XCTAssertTrue(list.has("claude", "machines"))
        XCTAssertEqual(list.launchable.map(\.id), ["claude", "codex", "opencode"])
        XCTAssertEqual(list.inMachines.map(\.id), ["claude"])
        XCTAssertEqual(ScheduleTarget.new.providers, ["claude", "codex", "opencode"])
        XCTAssertEqual(ScheduleTarget.reuse.providers, ["claude", "codex"])
        XCTAssertEqual(ScheduleTarget.session.providers, ["claude", "codex", "opencode", "gemini"])
    }

    /// Changing provider keeps only the choices the new one takes.
    func testChangingProviderResetsWhatNoLongerApplies() {
        let claude = options.choices(for: "claude"), codex = options.choices(for: "codex")
        let opencode = options.choices(for: "opencode")
        let pick = LaunchPick(model: "opus", effort: "high")
        XCTAssertEqual(pick.kept(from: options.choices(for: ""), to: claude), pick)
        XCTAssertEqual(LaunchPick(model: "my-model", effort: "max").kept(from: claude, to: claude), LaunchPick(model: "my-model", effort: "max"))
        XCTAssertEqual(pick.kept(from: claude, to: codex), LaunchPick(model: nil, effort: "high"))
        XCTAssertEqual(LaunchPick(model: "claude-sonnet-5-5", effort: "low").kept(from: claude, to: opencode), LaunchPick(model: "claude-sonnet-5-5", effort: nil))
        XCTAssertEqual(LaunchPick(model: "typed", effort: "max").kept(from: claude, to: codex), LaunchPick())
        XCTAssertEqual(pick.kept(from: claude, to: nil), LaunchPick())
    }

    /// A typed model is one word the worker would take.
    func testATypedModelIsOneWord() {
        XCTAssertEqual(LaunchPick.model("  gpt-5.5-codex \n"), "gpt-5.5-codex")
        XCTAssertEqual(LaunchPick.model("anthropic/claude-opus"), "anthropic/claude-opus")
        XCTAssertNil(LaunchPick.model(""))
        XCTAssertNil(LaunchPick.model("two words"))
        XCTAssertNil(LaunchPick.model("--yolo"))
        XCTAssertNil(LaunchPick.model(String(repeating: "m", count: 257)))
    }

    /// A new manager's team choice goes with its create only with the parts chosen.
    func testANewManagersTeamSendsOnlyWhatWasChosen() {
        XCTAssertNil(TeamChoices.create(provider: "claude", LaunchPick()))
        XCTAssertEqual(TeamChoices.create(provider: "claude", LaunchPick(effort: "max")), ["claude": ["effort": "max"]])
        XCTAssertEqual(
            TeamChoices.create(provider: "codex", LaunchPick(model: "gpt-5.5", effort: "high")),
            ["codex": ["model": "gpt-5.5", "effort": "high"]])
        // Changing provider keeps only what the new one takes, as the agent's own choice does.
        let claude = options.choices(for: "claude"), codex = options.choices(for: "codex")
        XCTAssertEqual(LaunchPick(model: "opus", effort: "max").kept(from: claude, to: codex), LaunchPick())
    }

    /// Unset shows "Default", with the config's fallback when there is one.
    func testDefaultsNameTheConfigsFallback() {
        XCTAssertEqual(LaunchPick.defaultLabel("high"), "Default (high)")
        XCTAssertEqual(LaunchPick.defaultLabel(nil), "Default")
        let claude = options.choices(for: "claude")
        XCTAssertEqual(LaunchPick.defaultLabel(claude?.team.effort), "Default (high)")
        XCTAssertEqual(LaunchPick.defaultLabel(claude?.team.model), "Default")
    }

    /// `team_choices` and `set_team_choice` answer every provider's choice; a
    /// change sends that provider's whole pair.
    func testTeamChoicesDecodeAndAChangeSendsTheWholePair() throws {
        let choices = try XCTUnwrap(TeamChoices(["choices": ["claude": ["model": "opus"], "codex": ["effort": "high"]]]))
        XCTAssertEqual(choices["claude"], LaunchPick(model: "opus"))
        XCTAssertEqual(choices["codex"], LaunchPick(effort: "high"))
        XCTAssertEqual(choices["omp"], LaunchPick())
        XCTAssertEqual(TeamChoices(["choices": [:]]), TeamChoices())
        XCTAssertNil(TeamChoices(["choices": ["claude": ["effort": 3]]]))
        XCTAssertNil(TeamChoices(["ok": true]))
        XCTAssertEqual(
            TeamChoices.set(topic: "t-lead", provider: "claude", LaunchPick(model: "opus", effort: "max")),
            ["topic": "t-lead", "provider": "claude", "model": "opus", "effort": "max"])
        // A part back to default is left out, so the worker uses the config's.
        XCTAssertEqual(
            TeamChoices.set(topic: "t-lead", provider: "claude", LaunchPick(effort: "max")),
            ["topic": "t-lead", "provider": "claude", "effort": "max"])
        XCTAssertEqual(TeamChoices.set(topic: "t-lead", provider: "omp", LaunchPick()), ["topic": "t-lead", "provider": "omp"])
        let fallback = options.choices(for: "claude")?.team
        XCTAssertEqual(choices.summary("claude", fallback: fallback), "opus, high effort (default)")
        XCTAssertEqual(choices.summary("codex", fallback: WireLaunchChoice(model: nil, effort: nil)), "its default model, high effort")
        XCTAssertEqual(
            TeamChoices().summary("opencode", fallback: WireLaunchChoice(model: "sonnet", effort: nil)),
            "sonnet (default), its default effort")
    }

    /// A change shows at once, the worker's answer replaces every choice, and a
    /// refusal shows what was saved again; one change per provider at a time.
    func testTheTeamScreenKeepsTheOldValuesOnARefusal() {
        var editor = TeamChoiceEditor()
        XCTAssertFalse(editor.change("claude", to: LaunchPick(effort: "max")), "nothing to change before the choices load")
        editor.loaded(TeamChoices(["claude": LaunchPick(model: "opus")]))
        XCTAssertEqual(editor.shown("claude"), LaunchPick(model: "opus"))
        XCTAssertEqual(editor.shown("codex"), LaunchPick())
        XCTAssertFalse(editor.change("claude", to: LaunchPick(model: "opus")), "nothing changed")
        XCTAssertTrue(editor.change("claude", to: LaunchPick(model: "opus", effort: "max")))
        XCTAssertTrue(editor.isSending("claude"))
        XCTAssertEqual(editor.shown("claude"), LaunchPick(model: "opus", effort: "max"))
        XCTAssertFalse(editor.change("claude", to: LaunchPick()), "one change at a time")
        // Another provider changes meanwhile.
        XCTAssertTrue(editor.change("codex", to: LaunchPick(effort: "high")))
        editor.answered("claude", TeamChoices(["claude": LaunchPick(model: "opus", effort: "max")]))
        XCTAssertFalse(editor.isSending("claude"))
        XCTAssertEqual(editor.shown("claude"), LaunchPick(model: "opus", effort: "max"))
        XCTAssertEqual(editor.shown("codex"), LaunchPick(effort: "high"), "still out, so still shown")
        editor.refused("codex")
        XCTAssertEqual(editor.shown("codex"), LaunchPick(), "refused: the old value again")
        // Back to default clears the provider's choice.
        XCTAssertTrue(editor.change("claude", to: LaunchPick()))
        editor.answered("claude", TeamChoices())
        XCTAssertEqual(editor.shown("claude"), LaunchPick())
    }

    // MARK: A fresh Vendetta

    func container(_ name: String, _ state: WireContainerState = .running, repo: String? = nil) -> WireContainerProject {
        WireContainerProject(
            name: name, state: state, repo: repo ?? "/home/nora/projects/\(name)", origin: .new, image_current: true,
            memory: "4g", agents: 0, unfetched: nil, shares: nil, error: nil)
    }

    func testChatsComesFirstThenTheServersProjectsThenThePersonsOwnContainerProjects() {
        let listed = [ProjectSession(name: "shop", cwd: "/home/nora/projects/shop")]
        XCTAssertEqual(
            ProjectSession.launchable(listed, containers: [container("shop"), container("groceries"), container("garden", .stopped)])
                .map(\.name),
            [Kit.constants.chats, "shop", "groceries", "garden"])
        // No tmux at all: the server lists none, and a container project is still offered.
        XCTAssertEqual(
            ProjectSession.launchable([], containers: [container("groceries")]),
            [.chats, ProjectSession(name: "groceries", cwd: "/home/nora/projects/groceries")])
        XCTAssertEqual(ProjectSession.launchable([], containers: []), [.chats])
    }

    /// Chats names no folder, even where the server lists its session with
    /// one: the worker makes each new chat its own.
    func testChatsIsOfferedOnceWithNoFolder() {
        let listed = [
            ProjectSession(name: Kit.constants.chats, cwd: "/home/nora/.local/share/vendetta/chats"),
            ProjectSession(name: "shop", cwd: "/home/nora/projects/shop"),
        ]
        let offered = ProjectSession.launchable(listed, containers: [])
        XCTAssertEqual(offered.map(\.name), [Kit.constants.chats, "shop"])
        XCTAssertEqual(offered.first?.cwd, "")
        XCTAssertTrue(offered.first?.isChats ?? false)
        // Another person's shared project of that name is theirs, not one's own Chats.
        XCTAssertFalse(ProjectSession(name: Kit.constants.chats, cwd: "", group: "g1", sharedBy: "Ana").isChats)
    }

    func testAContainerProjectStillBeingMadeIsNotOffered() {
        XCTAssertEqual(ProjectSession.launchable([], containers: [container("soup", .absent)]), [.chats])
        XCTAssertEqual(ProjectSession.launchable([], containers: [container("soup", repo: "")]), [.chats])
    }

    /// Its create job done, a project the list still reads absent is offered.
    func testAContainerProjectWhoseCreateIsDoneIsOffered() {
        let done = WireJob(
            id: "j1", kind: .projectCreate, person: nil, target: "soup", step: "ready", steps: ["ready"], labels: nil, step_label: nil, state: .done,
            error: nil, started_ms: 1, ended_ms: 2, title: nil, connect: nil)
        XCTAssertEqual(
            ProjectSession.launchable([], containers: [container("soup", .absent)], jobs: Jobs([done])).map(\.name), [Kit.constants.chats, "soup"])
        // Beside a project another person shares: both are offered.
        let share = WireReceivedShare(id: "r1", project: "recipes", group: "g-ana-recipes", by: "Ana", person: "ana", state: .linked)
        XCTAssertEqual(
            ProjectSession.launchable([], containers: [container("soup", .absent)], received: [share], jobs: Jobs([done])).map(\.id),
            [Kit.constants.chats, "soup", "g-ana-recipes"])
    }

    /// The worker answers `list_tmux_sessions` with no sessions when no tmux runs.
    func testNoSessionsIsAnEmptyList() {
        XCTAssertEqual(ProjectSession.list(["sessions": []]), [])
    }

    func testAProjectSharedBeforeAnyAgentRanIsOfferedByItsGroupWhileLinked() {
        let received = [
            WireReceivedShare(id: "s1", project: "qa-hello", group: "g7", by: "Test", person: "test", state: .linked),
            WireReceivedShare(id: "s2", project: "trip", group: "g8", by: "Boris", person: "boris", state: .unreachable),
            WireReceivedShare(id: "s3", project: "nogroup", group: nil, by: "Ana", person: "ana", state: .linked),
        ]
        let own = ProjectSession(name: "qa-hello", cwd: "/home/qa1/projects/qa-hello")
        let offered = ProjectSession.launchable([own], containers: [], received: received)
        XCTAssertEqual(offered, [.chats, own, ProjectSession(name: "qa-hello", cwd: "", group: "g7", sharedBy: "Test")])
        // An own project and a shared one of the same name are each their own row.
        XCTAssertEqual(offered.map(\.id), [Kit.constants.chats, "qa-hello", "g7"])
    }

    func testARunningAgentsModelChangesWhereItsProviderTakesIt() {
        let team = WireLaunchChoice(model: nil, effort: nil)
        let claude = LaunchChoices(provider: "claude", models: [WireLaunchModel(id: "opus", name: "Opus (latest)")], efforts: ["low"], live: true, team: team)
        let codex = LaunchChoices(provider: "codex", models: [], efforts: ["low"], live: false, team: team)
        XCTAssertTrue(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .running), claude))
        XCTAssertTrue(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .idle), claude))
        XCTAssertFalse(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .exited), claude))
        XCTAssertFalse(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .idle), codex))
        XCTAssertFalse(AgentChoice.offered(nil, claude))
        XCTAssertEqual(AgentChoice.set(topic: "t", LaunchPick(effort: "low")), ["topic": "t", "effort": "low"])
        XCTAssertEqual(
            AgentChoice.summary(WireAgentChoiceChange(model: "sonnet", effort: "low", queued: false, saved: true)),
            "Now on sonnet, low effort")
        XCTAssertEqual(
            AgentChoice.summary(WireAgentChoiceChange(model: nil, effort: "max", queued: true, saved: false)),
            "Switches to max effort when this turn ends")
    }
}
