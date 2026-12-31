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

    /// A running agent's logins as its details say them.
    func testRunningAgentsLogins() throws {
        let reply: JSON = ["provider": "omp", "logins": [
            ["provider": "claude", "source": "coordinator"], ["provider": "codex", "source": "own"],
        ]]
        let info = try reply.decode(AgentInfo.self)
        XCTAssertEqual(info.loginsLine(on: "desk"), "Claude on the coordinator · Codex on desk")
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
        let soup = ProjectSession(name: "soup", cwd: "", group: "g1", sharedBy: "Ana")
        XCTAssertEqual(ProjectSession.search(projects + [soup], "ana").map(\.name), ["soup"])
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
            AgentChoice.summary(WireAgentChoiceChange(model: "claude-sonnet-5-5", effort: nil, queued: false, saved: true, switching: nil), choices: changed.choices(for: "claude")),
            "Now on Sonnet 5.5")
    }

    /// A model picked before a newer list drops it keeps its name through later lists.
    func testAModelANewerListDropsKeepsItsName() throws {
        func listing(_ id: String, _ name: String) throws -> LaunchOptions {
            try XCTUnwrap(LaunchOptions([
                "default_provider": "claude", "ephemeral_after_ms": 1_800_000,
                "providers": [["provider": "claude", "models": [["id": .string(id), "name": .string(name)]], "team": [:]]],
            ]))
        }
        let old = try listing("claude-opus-5-5", "Opus 5.5")
        let new = try listing("claude-opus-5-6", "Opus 5.6")
        for options in [new.naming(from: old), new.naming(from: new.naming(from: old))] {
            let choices = try XCTUnwrap(options.with(harnesses: []).choices(for: ""))
            XCTAssertEqual(choices.models.map(\.id), ["claude-opus-5-6"])
            XCTAssertFalse(choices.suggests("claude-opus-5-5"))
            XCTAssertEqual(choices.name("claude-opus-5-5"), "Opus 5.5")
            XCTAssertEqual(choices.name("claude-haiku-4-5"), "claude-haiku-4-5")
        }
        // Listed again, it is named as the list now says.
        XCTAssertEqual(old.naming(from: new.naming(from: old)).choices(for: "")?.name("claude-opus-5-5"), "Opus 5.5")
        XCTAssertEqual(new.naming(from: nil), new)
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
        XCTAssertEqual(ScheduleTarget.new.providers, ["claude", "codex", "opencode"])
        XCTAssertEqual(ScheduleTarget.reuse.providers, ["claude", "codex"])
        XCTAssertEqual(ScheduleTarget.session.providers, ["claude", "codex", "opencode", "agy"])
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

    /// Unset shows "Default", with the config's fallback when there is one.
    func testDefaultsNameTheConfigsFallback() {
        XCTAssertEqual(LaunchPick.defaultLabel("high"), "Default (high)")
        XCTAssertEqual(LaunchPick.defaultLabel(nil), "Default")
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
        func fallback(_ model: String?, _ effort: String?) -> KitStartDefault {
            KitStartDefault(model: model, modelLabel: "Sonnet 5.5", effort: effort, effortLabel: "")
        }
        XCTAssertEqual(choices.summary("claude", fallback: fallback(nil, "high")), "opus, high effort (default)")
        XCTAssertEqual(choices.summary("codex", fallback: fallback(nil, nil)), "its default model, high effort")
        XCTAssertEqual(
            TeamChoices().summary("opencode", fallback: fallback("claude-sonnet-5-5", nil)),
            "Sonnet 5.5 (default), its default effort")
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

    func testChatsComesFirstThenTheServersProjects() {
        let listed = [ProjectSession(name: "shop", cwd: "/home/nora/projects/shop")]
        XCTAssertEqual(ProjectSession.launchable(listed).map(\.name), [Kit.constants.chats, "shop"])
        XCTAssertEqual(ProjectSession.launchable([]), [.chats])
    }

    /// Other people's projects follow one's own while their Vendetta answers, each its own though one's has its name.
    func testSharedProjectsAreOfferedAfterOnesOwn() throws {
        let groups = [
            ProjectGroup(id: "g2", name: "trip", sharedBy: "Boris", sharedState: .unreachable),
            ProjectGroup(id: "g1", name: "shop", sharedBy: "Ana", sharedState: .linked), ProjectGroup(id: "g3", name: "shop"),
        ]
        let offered = ProjectSession.launchable([ProjectSession(name: "shop", cwd: "/home/nora/projects/shop")], groups: groups)
        XCTAssertEqual(offered.map(\.title), [Kit.constants.chats, "shop", "shop · Ana"])
        XCTAssertEqual(offered.map(\.id), [Kit.constants.chats, "shop", "g1"])
        // Opened from either's screen, the form stands on that one and starts there.
        var form = NewAgentForm(opened: "shop · Ana")
        form.know(NewAgentForm.Known(projects: offered, listed: true, sandboxed: ["shop"]))
        XCTAssertEqual(form.project?.group, "g1")
        XCTAssertEqual(form.create["group"], "g1")
        XCTAssertEqual(form.rows["g1"]?.line, "Shared by Ana, in their sandbox")
        XCTAssertNil(form.shown.refused)
        // Ana's Vendetta goes away: the form stays on her project and waits.
        form.know(NewAgentForm.Known(projects: Array(offered.prefix(2)), listed: true, sandboxed: ["shop"], away: ["g1"]))
        XCTAssertEqual(form.project?.group, "g1")
        XCTAssertEqual(form.shown.refused, "Ana's Vendetta is unreachable")
        // She shares it no more: nothing to wait for.
        form.know(NewAgentForm.Known(projects: Array(offered.prefix(2)), listed: true, sandboxed: ["shop"]))
        XCTAssertEqual(form.shown.refused, "shop is no longer shared with you")
        form.know(NewAgentForm.Known(projects: offered, listed: true, sandboxed: ["shop"]))
        XCTAssertNil(form.shown.refused)
        form.open(from: "shop")
        XCTAssertNil(form.project?.group)
        XCTAssertNil(form.create["group"])
        // A manager starts in one's own: the row says so, and the form that stands there.
        form.pick(project: offered[2])
        form.manager = true
        XCTAssertEqual(form.rows["g1"]?.noPick, "A manager starts in your own projects only")
        XCTAssertNil(form.rows["shop"]?.noPick)
        XCTAssertTrue(form.blocked)
    }

    /// Chats names no project nor folder, even where the server lists it with
    /// one: the worker makes each new chat its own.
    func testChatsIsOfferedOnceWithNoFolder() {
        let listed = [
            ProjectSession(name: Kit.constants.chats, cwd: "/home/nora/.local/share/vendetta/chats"),
            ProjectSession(name: "shop", cwd: "/home/nora/projects/shop"),
        ]
        let offered = ProjectSession.launchable(listed)
        XCTAssertEqual(offered.map(\.name), [Kit.constants.chats, "shop"])
        XCTAssertTrue(offered.first?.isChats ?? false)
        // Another person's shared project of that name is theirs, not one's own Chats.
        XCTAssertFalse(ProjectSession(name: Kit.constants.chats, cwd: "", group: "g1", sharedBy: "Ana").isChats)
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

    /// `place` as a project named `project` words it (Chats when `chats`).
    func shown(_ place: WireProjectPlace, project: String = "", chats: Bool = false) -> PlaceView {
        ProjectSession(name: project, cwd: "", places: [place], builtIn: chats).view(place)
    }

    /// Auto first, and where an agent starts until the owner sets a computer;
    /// the folder stays the checkout of the project's own default.
    func testAutoIsTheDefaultUntilTheOwnerSetsAPlace() throws {
        func project(pinned: Bool) throws -> ProjectSession {
            let shop: JSON = [
                "id": "git:https://forge.test/me/shop", "name": "shop", "color": 4, "default_place": "host", "pinned": .bool(pinned),
                "auto": ["place": "auto", "kind": "host", "os": "", "tags": [], "clonable": true], "chats": false, "agents": 1,
                "places": [["place": "host", "os": "linux", "tags": [], "checkout": "/home/me/work/shop", "clonable": false]], "checkouts": [],
            ]
            return try XCTUnwrap(ProjectSession.list(["projects": [shop]]).first)
        }
        let auto = try project(pinned: false), pinned = try project(pinned: true)
        XCTAssertEqual(auto.defaultPlace, "auto")
        XCTAssertEqual(auto.cwd, "/home/me/work/shop")
        XCTAssertEqual(auto.placeViews.map(\.name), ["Auto", "This computer"])
        XCTAssertEqual(auto.placeViews[0].status, "Your computers in turn")
        XCTAssertEqual(ProjectPlace.symbol(auto.placeViews[0]), "arrow.triangle.2.circlepath")
        XCTAssertTrue(auto.picksPlace)
        XCTAssertEqual(pinned.defaultPlace, "host")
        XCTAssertEqual(pinned.placeViews.map(\.name), ["Auto", "This computer"])
    }

    /// Another worker of the fleet: with no checkout it clones there first;
    /// not linked now, it cannot start there and says so.
    func testAFleetWorkerIsAPlace() {
        let mac = WireProjectPlace(place: "mac", kind: .host, on: nil, os: "macos", tags: [], checkout: nil, clonable: true, refused: nil, reason: nil)
        XCTAssertEqual(ProjectPlace.title(mac.place), "mac")
        XCTAssertEqual(shown(mac).detail, "macOS")
        XCTAssertEqual(shown(mac).status, "Clones it there first")
        XCTAssertTrue(shown(mac).starts)
        let edge = WireProjectPlace(
            place: "edge", kind: .host, on: nil, os: "linux", tags: [], checkout: nil, clonable: false,
            refused: .workerUnreachable, reason: nil)
        XCTAssertFalse(shown(edge).starts)
        XCTAssertEqual(shown(edge).status, "Not reachable now")
        XCTAssertEqual(ProjectPlace.symbol(shown(mac)), "laptopcomputer")
        XCTAssertEqual(ProjectPlace.symbol(shown(edge)), "desktopcomputer")
    }

    /// A project's sandbox reads as one, after the hosts; one not made yet as new.
    func testASandboxReadsAsOne() {
        let fresh = WireProjectPlace(
            place: "shop", kind: .sandbox, on: nil, os: "linux", tags: [], checkout: nil, clonable: true, refused: nil, reason: nil)
        let made = WireProjectPlace(
            place: "mac/shop", kind: .sandbox, on: "mac", os: "linux", tags: [], checkout: "/src/shop", clonable: false,
            refused: nil, reason: nil)
        let host = WireProjectPlace(place: "host", kind: nil, on: nil, os: "linux", tags: [], checkout: "/h/shop", clonable: false, refused: nil, reason: nil)
        XCTAssertEqual(shown(fresh, project: "shop").name, "New sandbox for shop")
        XCTAssertEqual(shown(fresh, project: "shop").sandboxName, "new sandbox")
        XCTAssertEqual(shown(fresh).detail, "On this computer · Linux")
        XCTAssertEqual(shown(fresh).status, "Made first, with its own clone")
        XCTAssertEqual(shown(fresh, project: "shop").note, "Makes a sandbox for shop first")
        XCTAssertEqual(shown(made, project: "shop").name, "shop")
        XCTAssertEqual(shown(made).detail, "Sandbox on mac · Linux")
        XCTAssertEqual(ProjectPlace.symbol(shown(made)), "shippingbox")
        XCTAssertEqual(ProjectSession(name: "shop", cwd: "", places: [fresh, host, made]).placeViews.map(\.place), ["host", "shop", "mac/shop"])
    }

    /// A record reads with its places, the default first, and its checkout
    /// there or on this host as its folder.
    func testARecordReadsWithItsPlaces() {
        let list = ProjectSession.list(Self.records)
        XCTAssertTrue(list[0].isChats)
        XCTAssertEqual(list[0].cwd, "", "Chats names no folder: each chat gets its own")
        XCTAssertEqual(ProjectSession.launchable(list).first, list[0])
        let shop = list[1]
        XCTAssertEqual(shop.record, "git:https://forge.test/me/shop")
        XCTAssertEqual(shop.color, 4)
        XCTAssertEqual(shop.place(nil)?.place, "gpu")
        XCTAssertEqual(shop.place("mac")?.place, "mac")
        XCTAssertEqual(shop.place("nowhere")?.place, "gpu")
        // Its default place has no checkout yet: its folder is its first.
        XCTAssertEqual(shop.shortPath, "~/work/shop")
        XCTAssertEqual(ProjectPlace.title("host"), "This computer")
        XCTAssertEqual(shown(shop.places[0]).detail, "Linux · gpu, big")
        XCTAssertEqual(shown(list[2].places[0]).detail, "")
        XCTAssertEqual(shown(shop.places[0]).status, "Clones it there first")
        XCTAssertEqual(shown(shop.places[1]).status, "In ~/work/shop")
        XCTAssertEqual(shown(shop.places[2]).status, "forge.test does not answer from mac")
        XCTAssertEqual(shown(list[2].places[1]).status, "No checkout there, and it cannot be cloned")
        XCTAssertEqual(shop.places.map { shop.view($0).starts }, [true, true, false])
        // Only one's own record with more than one place asks where.
        XCTAssertEqual(list.map(\.offersPlaces), [false, true, true])
        XCTAssertFalse(ProjectSession(name: "soup", cwd: "/p/soup").offersPlaces)
        XCTAssertFalse(ProjectSession(name: "shop", cwd: "", group: "g1", sharedBy: "Ana").offersPlaces)
    }

    /// On a coordinator Chats lists each worker as a place: those that take a chat are offered,
    /// for a new chat to pick from.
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
        XCTAssertTrue(chats.places.allSatisfy { shown($0, chats: true).starts })
        XCTAssertEqual(shown(chats.places[1], chats: true).status, "In a folder of its own there")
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

    func testAManagersTeamDefaultsAreItsProjectsWorkflows() throws {
        let json = try JSON.parse(#"""
            {"default_provider": "claude", "ephemeral_after_ms": 0,
             "providers": [{"provider": "claude", "models": [], "team": {"model": "sonnet"}}],
             "project_teams": {"shop": {"claude": {"effort": "high"}}}}
            """#)
        let options = try XCTUnwrap(LaunchOptions(json))
        func team(_ project: String) -> KitStartDefault { options.offer("claude", team: project, own: nil).default }
        XCTAssertEqual([team("shop").model, team("shop").effort], [nil, "high"])
        XCTAssertEqual([team("web").model, team("web").effort], ["sonnet", nil])
        XCTAssertEqual([team("").model, team("").effort], ["sonnet", nil])
    }

    /// What runs with nothing picked is the menu's marked entry; only one not known or not listed has words
    /// of its own, and a team's Default always.
    func testAMenuMarksWhatRunsWithNothingPicked() {
        let opus = WireLaunchModel(id: "opus", name: "Opus 5.5", login: nil, source: nil, efforts: nil)
        let choices = LaunchChoices(provider: "claude", models: [opus], team: WireLaunchChoice(model: nil, effort: nil))
        func start(_ model: String?, _ label: String) -> KitStartDefault {
            KitStartDefault(model: model, modelLabel: label, effort: "high", effortLabel: "high")
        }
        func menu(_ picked: String?, _ start: KitStartDefault, team: Bool = false) -> [String?] {
            let menu = LaunchMenu.models(choices, picked: picked, start: start, team: team)
            return [menu.value, menu.selected] + menu.items.map(\.name)
        }
        XCTAssertEqual(menu(nil, start("opus", "Opus 5.5")), ["Opus 5.5", "opus", "Opus 5.5"])
        XCTAssertEqual(menu(nil, start(nil, "Chosen by Claude")), ["Chosen by Claude", nil, "Chosen by Claude", "Opus 5.5"])
        XCTAssertEqual(menu(nil, start("house", "house")), ["house", nil, "house", "Opus 5.5"])
        XCTAssertEqual(menu("mine", start("opus", "Opus 5.5")), ["mine", "mine", "Opus 5.5", "mine"])
        XCTAssertEqual(menu(nil, start("opus", "Opus 5.5"), team: true), ["Default (Opus 5.5)", nil, "Default (Opus 5.5)", "Opus 5.5"])
        XCTAssertEqual(menu("opus", start(nil, "Chosen by Claude"), team: true), ["Opus 5.5", "opus", "Default", "Opus 5.5"])
        let efforts = LaunchMenu.efforts(["low", "high"], picked: nil, start: start("opus", "Opus 5.5"))
        XCTAssertEqual([efforts.value, efforts.selected] + efforts.items.map(\.id), ["high", "high", "low", "high"])
    }

    func testARunningAgentsModelChangesWhereItsProviderTakesIt() {
        let team = WireLaunchChoice(model: nil, effort: nil)
        let claude = LaunchChoices(provider: "claude", models: [WireLaunchModel(id: "opus", name: "Opus (latest)", login: nil, source: nil, efforts: nil)], efforts: ["low"], live: true, team: team)
        let codex = LaunchChoices(provider: "codex", models: [], efforts: ["low"], live: false, team: team)
        XCTAssertTrue(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .running), claude))
        XCTAssertTrue(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .idle), claude))
        XCTAssertFalse(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .exited), claude))
        XCTAssertFalse(AgentChoice.offered(Topic(id: "t", title: "Fix", state: .idle), codex))
        XCTAssertFalse(AgentChoice.offered(nil, claude))
        XCTAssertEqual(AgentChoice.set(topic: "t", LaunchPick(effort: "low")), ["topic": "t", "effort": "low"])
        XCTAssertEqual(
            AgentChoice.summary(WireAgentChoiceChange(model: "sonnet", effort: "low", queued: false, saved: true, switching: nil)),
            "Now on sonnet, low effort")
        XCTAssertEqual(
            AgentChoice.summary(WireAgentChoiceChange(model: nil, effort: "max", queued: true, saved: false, switching: nil)),
            "Switches to max effort when this turn ends")
    }
}
