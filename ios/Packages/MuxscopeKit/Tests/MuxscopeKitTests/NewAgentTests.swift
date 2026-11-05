import XCTest

@testable import MuxscopeKit

final class NewAgentTests: XCTestCase {
    let projects = [
        ProjectSession(name: "shop", cwd: "/home/me/work/shop"),
        ProjectSession(name: "dot", cwd: "/home/me/dot"),
        ProjectSession(name: "muxscope-wt", cwd: "/home/me/projects/muxscope-wt"),
        ProjectSession(name: "peak-coach", cwd: "/home/me/projects/coach"),
        ProjectSession(name: "Muxscope", cwd: "/Users/me/projects/muxscope"),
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
        XCTAssertEqual(ProjectSession.search(projects, "MUX").map(\.name), ["muxscope-wt", "Muxscope"])
        XCTAssertEqual(ProjectSession.search(projects, "c").map(\.name), ["muxscope-wt", "peak-coach", "Muxscope"])
        XCTAssertEqual(ProjectSession.search(projects, "sco").map(\.name), ["muxscope-wt", "Muxscope"])
        XCTAssertEqual(ProjectSession.search(projects, "S").map(\.name), ["shop", "muxscope-wt", "peak-coach", "Muxscope"])
        XCTAssertEqual(ProjectSession.search(projects, "coach").map(\.name), ["peak-coach"])
        XCTAssertEqual(ProjectSession.search(projects, "work").map(\.name), ["shop"])
        XCTAssertEqual(ProjectSession.search(projects, "projects/").map(\.name), ["muxscope-wt", "peak-coach", "Muxscope"])
        XCTAssertEqual(ProjectSession.search(projects, "pérsonal").map(\.name), ["peak-coach"])
        XCTAssertEqual(ProjectSession.search(projects, "nothing"), [])
        // The home folder is ~, so its name matches no project.
        XCTAssertEqual(ProjectSession.search(projects, "home"), [])
        XCTAssertEqual(projects[0].shortPath, "~/work/shop")
        XCTAssertEqual(projects[4].shortPath, "~/projects/muxscope")
        XCTAssertEqual(ProjectSession(name: "root", cwd: "/srv/home/x").shortPath, "/srv/home/x")
    }

    let options = LaunchOptions([
        "default_provider": "claude",
        "providers": [
            ["provider": "claude", "models": ["opus", "sonnet"], "efforts": ["low", "high", "max"], "team": ["effort": "high"]],
            ["provider": "codex", "models": [], "efforts": ["low", "high", "xhigh"], "team": [:]],
            ["provider": "opencode", "models": ["sonnet"], "efforts": [], "team": ["model": "sonnet"]],
        ],
    ])!

    /// The default provider's choices stand for "Default".
    func testLaunchOptionsDecodeAndNameTheDefault() {
        XCTAssertEqual(options.defaultProvider, "claude")
        XCTAssertEqual(options.choices(for: "")?.provider, "claude")
        XCTAssertEqual(options.choices(for: "codex")?.efforts, ["low", "high", "xhigh"])
        XCTAssertEqual(options.choices(for: "claude")?.team, WireLaunchChoice(model: nil, effort: "high"))
        XCTAssertNil(options.choices(for: "omp"))
        XCTAssertNil(LaunchOptions(["sessions": []]))
    }

    /// Changing provider keeps only the choices the new one takes.
    func testChangingProviderResetsWhatNoLongerApplies() {
        let claude = options.choices(for: "claude"), codex = options.choices(for: "codex")
        let opencode = options.choices(for: "opencode")
        let pick = LaunchPick(model: "opus", effort: "high")
        XCTAssertEqual(pick.kept(from: options.choices(for: ""), to: claude), pick)
        XCTAssertEqual(LaunchPick(model: "my-model", effort: "max").kept(from: claude, to: claude), LaunchPick(model: "my-model", effort: "max"))
        XCTAssertEqual(pick.kept(from: claude, to: codex), LaunchPick(model: nil, effort: "high"))
        XCTAssertEqual(LaunchPick(model: "sonnet", effort: "low").kept(from: claude, to: opencode), LaunchPick(model: "sonnet", effort: nil))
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
}
