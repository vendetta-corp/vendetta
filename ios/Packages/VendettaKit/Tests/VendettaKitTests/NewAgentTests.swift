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

    static let placed: JSON = [
        "default_provider": "claude", "ephemeral_after_ms": 1,
        "providers": [
            ["provider": "claude", "models": [["id": "opus", "name": "Opus", "login": "claude"]], "team": [:],
             "logins": [
                ["provider": "claude", "source": "own", "label": "Claude · This worker"],
                ["provider": "claude", "source": "coordinator", "label": "Claude · Coordinator"],
             ],
             "default_login": ["provider": "claude", "source": "own"]],
            ["provider": "omp", "models": [
                ["id": "anthropic/opus", "name": "Opus", "login": "claude"],
                ["id": "openai-codex/gpt-5.5", "name": "GPT-5.5", "login": "codex"],
                ["id": "local/qwen", "name": "Qwen", "login": "native"],
            ], "team": [:],
             "logins": [
                ["provider": "claude", "source": "own", "label": "Claude · This worker"],
                ["provider": "claude", "source": "coordinator", "label": "Claude · Coordinator"],
                ["provider": "codex", "source": "coordinator", "label": "ChatGPT · Coordinator"],
                ["provider": "native", "source": "own", "label": "omp's own login"],
             ],
             "default_login": ["provider": "claude", "source": "own"]],
        ],
        "placement": ["gpu-box": [
            "claude": ["reason": "Claude stays off the GPU box"],
            "omp": ["logins": [["provider": "claude", "source": "own", "reason": "Own Claude stays home"]],
                    "default_login": ["provider": "codex", "source": "coordinator"]],
        ]],
    ]

    /// The Login row: every login, the place's refusals with their reasons,
    /// its default preselected, and a refused pick giving way to it.
    func testLoginRowFollowsThePlace() throws {
        let options = try XCTUnwrap(LaunchOptions(Self.placed))
        let home = options.loginRow("omp", place: "host")
        XCTAssertEqual(
            home.logins.map(\.label),
            ["Claude · This worker", "Claude · Coordinator", "ChatGPT · Coordinator", "omp's own login"])
        XCTAssertEqual(home.preselected?.id, "claude=own")
        XCTAssertEqual(home.login("native=own")?.wire, ["provider": "native", "source": "own"])
        let gpu = options.loginRow("omp", place: "gpu-box")
        XCTAssertEqual(gpu.logins.map(\.reason), ["Own Claude stays home", nil, nil, nil])
        XCTAssertEqual(gpu.preselected?.id, "codex=coordinator")
        XCTAssertTrue(gpu.refuses("claude=own"))
        XCTAssertEqual(gpu.login("claude=own")?.id, "codex=coordinator")
        XCTAssertEqual(gpu.login("claude=coordinator")?.id, "claude=coordinator")
        XCTAssertEqual(options.loginRow("claude", place: nil).preselected?.label, "Claude · This worker")
    }

    /// A refused harness says why, and the sheet moves to an allowed one.
    func testRefusedHarnessGivesWay() throws {
        let options = try XCTUnwrap(LaunchOptions(Self.placed))
        XCTAssertEqual(options.harnessDenied("", place: "gpu-box"), "Claude stays off the GPU box")
        XCTAssertNil(options.harnessDenied("omp", place: "gpu-box"))
        XCTAssertNil(options.harnessDenied("claude", place: "host"))
        XCTAssertEqual(options.allowedProvider("", place: "gpu-box"), "omp")
        XCTAssertEqual(options.allowedProvider("claude", place: "host"), "claude")
    }

    /// Under the choices, one line per refusal: harnesses, then the chosen one's logins.
    func testPlacementNotesSayWhatThePlaceRefuses() throws {
        let options = try XCTUnwrap(LaunchOptions(Self.placed))
        XCTAssertEqual(
            options.placementNotes("omp", place: "gpu-box") { $0 },
            ["claude can't start here: Claude stays off the GPU box",
             "Claude · This worker can't be used here: Own Claude stays home"])
        XCTAssertEqual(options.placementNotes("omp", place: "host") { $0 }, [])
    }

    /// The models shown are the picked login's.
    func testModelsFollowTheLogin() throws {
        let options = try XCTUnwrap(LaunchOptions(Self.placed))
        let row = options.loginRow("omp", place: nil)
        XCTAssertEqual(options.choices(for: "omp", on: row.login("codex=coordinator"))?.models.map(\.id), ["openai-codex/gpt-5.5"])
        XCTAssertEqual(options.choices(for: "omp", on: row.login("native=own"))?.models.map(\.id), ["local/qwen"])
        XCTAssertEqual(options.choices(for: "omp", on: nil)?.models.count, 3)
    }

    /// A running agent's logins as its details say them.
    func testRunningAgentsLogins() throws {
        let reply: JSON = ["provider": "omp", "logins": [
            ["provider": "claude", "source": "coordinator"], ["provider": "codex", "source": "own"],
        ]]
        let info = try reply.decode(AgentInfo.self)
        XCTAssertEqual(info.loginsLine, "Claude: Coordinator · Codex: This worker")
    }

    /// Without a query the server's order stays: most recently used first.
    func testProjectsKeepTheServersOrder() {
        XCTAssertEqual(ProjectSession.search(projects, ""), projects)
        XCTAssertEqual(ProjectSession.search(projects, "  "), projects)
        XCTAssertEqual(
            ProjectSession.list(Self.records).map(\.name), [Kit.constants.chats, "shop", "notes"])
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
            ["id": "claude", "name": "Claude", "capabilities": ["launch", "transcripts", "sandboxes"], "efforts": [], "launchable": true, "running": true],
            ["id": "codex", "name": "Codex", "capabilities": ["launch", "transcripts"], "efforts": [], "launchable": true, "running": true],
            ["id": "opencode", "name": "OpenCode", "capabilities": ["launch"], "efforts": [], "launchable": true, "running": true],
            ["id": "agy", "name": "Antigravity", "capabilities": ["transcripts", "sandboxes"], "efforts": [], "launchable": false, "running": true],
        ])
        KnownHarnesses.current = list
        defer { KnownHarnesses.current = [] }
        XCTAssertEqual(KnownHarnesses.name("codex"), "Codex")
        XCTAssertEqual(KnownHarnesses.name("pi-agent"), "pi-agent")
        XCTAssertEqual(KnownHarnesses.name(""), "Agent")
        XCTAssertNil(list.harness("pi-agent"))
        XCTAssertFalse(list.has("pi-agent", "launch"))
        XCTAssertTrue(list.has("claude", "sandboxes"))
        XCTAssertEqual(list.launchable.map(\.id), ["claude", "codex", "opencode"])
        XCTAssertEqual(list.inSandboxes.map(\.id), ["claude"])
        XCTAssertEqual(ScheduleTarget.new.providers, ["claude", "codex", "opencode"])
        XCTAssertEqual(ScheduleTarget.reuse.providers, ["claude", "codex"])
        XCTAssertEqual(ScheduleTarget.session.providers, ["claude", "codex", "opencode", "agy"])
    }

    /// A sandbox launch takes the chosen harness, else the default, else Claude,
    /// whatever order the list has, else the first sandboxes run.
    func testASandboxLaunchFallsBackToClaudeWhateverTheOrder() {
        let list = harnesses([
            ["id": "codex", "name": "Codex", "capabilities": ["launch"], "efforts": [], "launchable": true, "running": true],
            ["id": "omp", "name": "OMP", "capabilities": ["launch", "sandboxes"], "efforts": [], "launchable": true, "running": true],
            ["id": "claude", "name": "Claude", "capabilities": ["launch", "sandboxes"], "efforts": [], "launchable": true, "running": true],
        ])
        XCTAssertEqual(list.sandboxProvider("omp", default: "claude"), "omp")
        XCTAssertEqual(list.sandboxProvider("codex", default: "omp"), "omp")
        XCTAssertEqual(list.sandboxProvider("codex", default: "codex"), "claude")
        XCTAssertEqual(list.sandboxProvider("", default: nil), "claude")
        let ompOnly = harnesses([
            ["id": "omp", "name": "OMP", "capabilities": ["launch", "sandboxes"], "efforts": [], "launchable": true, "running": true],
        ])
        XCTAssertEqual(ompOnly.sandboxProvider("codex", default: "codex"), "omp")
        XCTAssertNil(harnesses([]).sandboxProvider("claude", default: "claude"))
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

    func sandboxProject(_ name: String, _ state: WireSandboxProjectState = .running, repo: String? = nil) -> WireSandboxProject {
        WireSandboxProject(
            name: name, state: state, repo: repo ?? "/home/nora/projects/\(name)", origin: .new, image_current: true,
            memory: "4g", agents: 0, unfetched: nil, shares: nil, error: nil, host: nil)
    }

    func testChatsComesFirstThenTheServersProjectsThenThePersonsOwnSandboxProjects() {
        let listed = [ProjectSession(name: "shop", cwd: "/home/nora/projects/shop")]
        XCTAssertEqual(
            ProjectSession.launchable(listed, sandboxes: [sandboxProject("shop"), sandboxProject("groceries"), sandboxProject("garden", .stopped)])
                .map(\.name),
            [Kit.constants.chats, "shop", "groceries", "garden"])
        // No tmux at all: the server lists none, and a sandbox project is still offered.
        XCTAssertEqual(
            ProjectSession.launchable([], sandboxes: [sandboxProject("groceries")]),
            [.chats, ProjectSession(name: "groceries", cwd: "/home/nora/projects/groceries")])
        XCTAssertEqual(ProjectSession.launchable([], sandboxes: []), [.chats])
    }

    /// Chats names no project nor folder, even where the server lists it with
    /// one: the worker makes each new chat its own.
    func testChatsIsOfferedOnceWithNoFolder() {
        let listed = [
            ProjectSession(name: Kit.constants.chats, cwd: "/home/nora/.local/share/vendetta/chats"),
            ProjectSession(name: "shop", cwd: "/home/nora/projects/shop"),
        ]
        let offered = ProjectSession.launchable(listed, sandboxes: [])
        XCTAssertEqual(offered.map(\.name), [Kit.constants.chats, "shop"])
        XCTAssertEqual(offered.first?.createArgs(place: nil), [:])
        XCTAssertTrue(offered.first?.isChats ?? false)
        // Another person's shared project of that name is theirs, not one's own Chats.
        XCTAssertFalse(ProjectSession(name: Kit.constants.chats, cwd: "", group: "g1", sharedBy: "Ana").isChats)
    }

    func testASandboxProjectStillBeingMadeIsNotOffered() {
        XCTAssertEqual(ProjectSession.launchable([], sandboxes: [sandboxProject("soup", .absent)]), [.chats])
        XCTAssertEqual(ProjectSession.launchable([], sandboxes: [sandboxProject("soup", repo: "")]), [.chats])
    }

    /// Its create job done, a project the list still reads absent is offered.
    func testASandboxProjectWhoseCreateIsDoneIsOffered() {
        let done = WireJob(
            id: "j1", kind: .projectCreate, person: nil, target: "soup", step: "ready", steps: ["ready"], labels: nil, step_label: nil, state: .done,
            error: nil, started_ms: 1, ended_ms: 2, title: nil, connect: nil)
        XCTAssertEqual(
            ProjectSession.launchable([], sandboxes: [sandboxProject("soup", .absent)], jobs: Jobs([done])).map(\.name), [Kit.constants.chats, "soup"])
        // Beside a project another person shares: both are offered.
        let share = WireReceivedShare(id: "r1", project: "recipes", group: "g-ana-recipes", by: "Ana", person: "ana", state: .linked)
        XCTAssertEqual(
            ProjectSession.launchable([], sandboxes: [sandboxProject("soup", .absent)], received: [share], jobs: Jobs([done])).map(\.id),
            [Kit.constants.chats, "soup", "g-ana-recipes"])
    }

    /// An answer that cannot be read lists none.
    func testAnUnreadableAnswerIsAnEmptyList() {
        XCTAssertEqual(ProjectSession.list(["projects": [["id": "x"]]]), [])
        XCTAssertEqual(ProjectSession.list([:]), [])
    }

    /// `agents projects` as a worker with records answers it: Chats, a project
    /// on this host and a sandbox, and one with no remote.
    static let records: JSON = [
        "projects": [
            ["id": "chats", "name": "Chats", "color": 0, "default_place": "host", "chats": true, "agents": 2,
             "places": [["place": "host", "os": "linux", "tags": [], "checkout": "/home/me/chats", "clonable": false]],
             "checkouts": []],
            ["id": "git:https://forge.test/me/shop", "name": "shop", "color": 4, "default_place": "gpu", "chats": false, "agents": 1,
             "places": [
                ["place": "gpu", "os": "linux", "tags": ["gpu", "big"], "clonable": true],
                ["place": "host", "os": "linux", "tags": [], "checkout": "/home/me/work/shop", "clonable": false],
                ["place": "mac", "os": "macos", "tags": [], "clonable": false, "refused": "project_unreachable",
                 "reason": "forge.test does not answer from mac"],
             ],
             "checkouts": [
                ["place": "host", "path": "/home/me/work/shop", "name": "shop", "gone": false],
                ["place": "host", "path": "/home/me/work/shop-wt/fix", "name": "fix", "gone": false],
             ]],
            ["id": "local:host:ab12", "name": "notes", "color": 7, "default_place": "host", "chats": false, "agents": 0,
             "places": [
                ["place": "host", "os": "", "tags": [], "checkout": "/home/me/notes", "clonable": false],
                ["place": "gpu", "os": "linux", "tags": ["gpu"], "clonable": false, "refused": "project_no_checkout"],
             ],
             "checkouts": [["place": "host", "path": "/home/me/notes", "name": "notes", "gone": false]]],
        ]
    ]

    /// Another worker of the fleet: with no checkout it clones there first;
    /// not linked now, it cannot start there and says so.
    func testAFleetWorkerIsAPlace() {
        let mac = WireProjectPlace(place: "mac", kind: .host, on: nil, os: "macos", tags: [], checkout: nil, clonable: true, refused: nil, reason: nil)
        XCTAssertEqual(ProjectPlace.title(mac.place), "mac")
        XCTAssertEqual(ProjectPlace.detail(mac), "macOS")
        XCTAssertEqual(ProjectPlace.status(mac), "Clones it there first")
        XCTAssertTrue(ProjectPlace.starts(mac))
        let edge = WireProjectPlace(
            place: "edge", kind: .host, on: nil, os: "linux", tags: [], checkout: nil, clonable: false,
            refused: .workerUnreachable, reason: nil)
        XCTAssertFalse(ProjectPlace.starts(edge))
        XCTAssertEqual(ProjectPlace.status(edge), "Not reachable now")
        XCTAssertEqual(ProjectPlace.symbol(mac), "laptopcomputer")
        XCTAssertEqual(ProjectPlace.symbol(edge), "desktopcomputer")
    }

    /// A project's sandbox reads as one, after the hosts; one not made yet as new.
    func testASandboxReadsAsOne() {
        let fresh = WireProjectPlace(
            place: "shop", kind: .sandbox, on: nil, os: "linux", tags: [], checkout: nil, clonable: true, refused: nil, reason: nil)
        let made = WireProjectPlace(
            place: "mac/shop", kind: .sandbox, on: "mac", os: "linux", tags: [], checkout: "/src/shop", clonable: false,
            refused: nil, reason: nil)
        let host = WireProjectPlace(place: "host", kind: nil, on: nil, os: "linux", tags: [], checkout: "/h/shop", clonable: false, refused: nil, reason: nil)
        XCTAssertEqual(ProjectPlace.name(fresh, project: "shop"), "New sandbox for shop")
        XCTAssertEqual(ProjectPlace.chip(fresh, project: "shop"), "In a new sandbox")
        XCTAssertEqual(ProjectPlace.detail(fresh), "On this host · Linux")
        XCTAssertEqual(ProjectPlace.status(fresh), "Made first, with its own clone")
        XCTAssertEqual(ProjectPlace.note(fresh, project: "shop"), "Makes a sandbox for shop on this host first")
        XCTAssertEqual(ProjectPlace.name(made, project: "shop"), "shop")
        XCTAssertEqual(ProjectPlace.detail(made), "Sandbox on mac · Linux")
        XCTAssertEqual(ProjectPlace.symbol(made), "shippingbox")
        XCTAssertEqual(ProjectPlace.groups([fresh, host, made]).hosts, [host])
        XCTAssertEqual(ProjectPlace.groups([fresh, host, made]).sandboxes, [fresh, made])
    }

    /// A record reads with its places, the default first, and its checkout
    /// there or on this host as its folder.
    func testARecordReadsWithItsPlaces() {
        let list = ProjectSession.list(Self.records)
        XCTAssertTrue(list[0].isChats)
        XCTAssertEqual(list[0].cwd, "", "Chats names no folder: each chat gets its own")
        XCTAssertEqual(ProjectSession.launchable(list, sandboxes: []).first, list[0])
        let shop = list[1]
        XCTAssertEqual(shop.record, "git:https://forge.test/me/shop")
        XCTAssertEqual(shop.color, 4)
        XCTAssertEqual(shop.place(nil)?.place, "gpu")
        XCTAssertEqual(shop.place("mac")?.place, "mac")
        XCTAssertEqual(shop.place("nowhere")?.place, "gpu")
        // Its default place has no checkout yet: its folder is its first.
        XCTAssertEqual(shop.shortPath, "~/work/shop")
        XCTAssertEqual(ProjectPlace.title("host"), "This host")
        XCTAssertEqual(ProjectPlace.detail(shop.places[0]), "Linux · gpu, big")
        XCTAssertEqual(ProjectPlace.detail(list[2].places[0]), "")
        XCTAssertEqual(ProjectPlace.status(shop.places[0]), "Clones it there first")
        XCTAssertEqual(ProjectPlace.status(shop.places[1]), "In ~/work/shop")
        XCTAssertEqual(ProjectPlace.status(shop.places[2]), "forge.test does not answer from mac")
        XCTAssertEqual(ProjectPlace.status(list[2].places[1]), "No checkout there, and it cannot be cloned")
        XCTAssertEqual(shop.places.map { ProjectPlace.starts($0) }, [true, true, false])
        // Only one's own record with more than one place asks where.
        XCTAssertEqual(list.map(\.offersPlaces), [false, true, true])
        XCTAssertFalse(ProjectSession(name: "soup", cwd: "/p/soup").offersPlaces)
        XCTAssertFalse(ProjectSession(name: "shop", cwd: "", group: "g1", sharedBy: "Ana").offersPlaces)
    }

    /// Chats names nothing; a record its id, and its place away from the
    /// default; a sandbox project the records do not list its folder.
    func testCreateNamesTheRecordAndPlace() {
        let list = ProjectSession.list(Self.records)
        XCTAssertEqual(list[0].createArgs(place: "host"), [:])
        XCTAssertEqual(list[1].createArgs(place: nil), ["project_id": "git:https://forge.test/me/shop"])
        XCTAssertEqual(list[1].createArgs(place: "gpu"), ["project_id": "git:https://forge.test/me/shop"])
        XCTAssertEqual(list[1].createArgs(place: "host"), ["project_id": "git:https://forge.test/me/shop", "place": "host"])
        XCTAssertEqual(list[1].createArgs(place: "nowhere"), ["project_id": "git:https://forge.test/me/shop"])
        XCTAssertEqual(ProjectSession(name: "soup", cwd: "/p/soup").createArgs(place: nil), ["project": "soup", "cwd": "/p/soup"])
    }

    /// On a coordinator Chats lists each worker as a place: those that take a chat are offered,
    /// and one away from this worker's own starts with Chats' id and the place.
    func testChatsOffersTheWorkersThatTakeAChat() throws {
        let fleet: JSON = [
            "projects": [
                ["id": "chats", "name": "Chats", "color": 0, "default_place": "desk", "chats": true, "agents": 2,
                 "places": [
                    ["place": "desk", "os": "linux", "tags": [], "checkout": "/home/me/chats", "clonable": false],
                    ["place": "vm/build", "os": "linux", "tags": [], "clonable": false],
                    ["place": "vm", "os": "linux", "tags": [], "clonable": false],
                    ["place": "mac", "os": "macos", "tags": [], "clonable": false, "refused": "place_unknown"],
                 ],
                 "checkouts": []]
            ]
        ]
        let chats = try XCTUnwrap(ProjectSession.list(fleet).first)
        XCTAssertTrue(chats.isChats)
        XCTAssertEqual(chats.places.map(\.place), ["desk", "vm/build", "vm"])
        XCTAssertTrue(chats.picksPlace)
        XCTAssertEqual(chats.place(nil)?.place, "desk")
        XCTAssertTrue(chats.places.allSatisfy { ProjectPlace.starts($0, chats: true) })
        XCTAssertEqual(ProjectPlace.status(chats.places[1], chats: true), "In a folder of its own there")
        XCTAssertEqual(chats.createArgs(place: nil), [:])
        XCTAssertEqual(chats.createArgs(place: "host"), [:], "this worker's own, on a direct pairing")
        XCTAssertEqual(chats.createArgs(place: "vm/build"), ["project_id": "chats", "place": "vm/build"])
        XCTAssertEqual(chats.createArgs(place: "vm"), ["project_id": "chats", "place": "vm"])
        XCTAssertEqual(chats.createArgs(place: "mac"), [:])
        // A coordinator names a worker's place plainly and a sandbox on it.
        XCTAssertEqual(ProjectPlace.title("desk"), "desk")
        XCTAssertEqual(ProjectPlace.title("vm/build"), "build on vm")
        // A single worker's Chats picks nothing.
        XCTAssertFalse(ProjectSession.list(Self.records)[0].picksPlace)
    }

    /// A chat row's checkout line: its folder, cut from the start a folder
    /// at a time, and its branch whole.
    func testCheckoutLine() {
        func line(_ cwd: String?, _ branch: String?) -> CheckoutLine? {
            CheckoutLine(WireTopicCheckout(place: "host", path: "/p", name: "p", branch: branch, cwd: cwd))
        }
        let worktree = line("~/projects/vendetta-wt/coord-proxies2", "coord-proxies2")
        XCTAssertEqual(worktree?.text(), "~/projects/vendetta-wt/coord-proxies2 · coord-proxies2")
        XCTAssertEqual(worktree?.folders, ["~/projects/vendetta-wt/coord-proxies2", "…/vendetta-wt/coord-proxies2", "…/coord-proxies2"])
        XCTAssertEqual(worktree?.text(folder: 1), "…/vendetta-wt/coord-proxies2 · coord-proxies2")
        XCTAssertEqual(worktree?.text(folder: 9), "…/coord-proxies2 · coord-proxies2")
        XCTAssertEqual(line("~/projects/vendetta", "main")?.text(), "~/projects/vendetta · main")
        XCTAssertEqual(line("/srv/x/y/", nil)?.folders, ["/srv/x/y", "…/x/y", "…/y"])
        XCTAssertEqual(line("~", nil)?.folders, ["~"])
        // Only one known: that one.
        XCTAssertEqual(line(nil, "main")?.text(), "main")
        XCTAssertEqual(line("~/p", nil)?.text(), "~/p")
        XCTAssertNil(line(nil, nil))
        XCTAssertNil(line("", ""))
        XCTAssertNil(CheckoutLine(nil))
    }

    func testAProjectSharedBeforeAnyAgentRanIsOfferedByItsGroupWhileLinked() {
        let received = [
            WireReceivedShare(id: "s1", project: "qa-hello", group: "g7", by: "Test", person: "test", state: .linked),
            WireReceivedShare(id: "s2", project: "trip", group: "g8", by: "Boris", person: "boris", state: .unreachable),
            WireReceivedShare(id: "s3", project: "nogroup", group: nil, by: "Ana", person: "ana", state: .linked),
        ]
        let own = ProjectSession(name: "qa-hello", cwd: "/home/qa1/projects/qa-hello")
        let offered = ProjectSession.launchable([own], sandboxes: [], received: received)
        XCTAssertEqual(offered, [.chats, own, ProjectSession(name: "qa-hello", cwd: "", group: "g7", sharedBy: "Test")])
        // An own project and a shared one of the same name are each their own row.
        XCTAssertEqual(offered.map(\.id), [Kit.constants.chats, "qa-hello", "g7"])
    }

    func testAManagersTeamDefaultsAreItsProjectsWorkflows() throws {
        let json = try JSON.parse(#"""
            {"default_provider": "claude", "ephemeral_after_ms": 0,
             "providers": [{"provider": "claude", "models": [], "team": {"model": "sonnet"}}],
             "project_teams": {"shop": {"claude": {"effort": "high"}}}}
            """#)
        let options = try XCTUnwrap(LaunchOptions(json))
        let claude = try XCTUnwrap(options.choices(for: "claude"))
        XCTAssertEqual(options.team(claude, in: "shop"), WireLaunchChoice(model: nil, effort: "high"))
        XCTAssertEqual(options.team(claude, in: "web"), WireLaunchChoice(model: "sonnet", effort: nil))
        XCTAssertEqual(options.team(claude, in: nil), WireLaunchChoice(model: "sonnet", effort: nil))
    }

    func testARunningAgentsModelChangesWhereItsProviderTakesIt() {
        let team = WireLaunchChoice(model: nil, effort: nil)
        let claude = LaunchChoices(provider: "claude", models: [WireLaunchModel(id: "opus", name: "Opus (latest)", login: nil, source: nil)], efforts: ["low"], live: true, team: team)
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
