import VendettaKit
import WebKit
import XCTest

@testable import Vendetta

/// An app in use opened by `page_view`, its live state, and Save as app, against the mock's
/// apps (MockApps): the route from the Apps page's row, `open`, watch and `page_state`, a
/// reconnect's watch again, a preview's refusals, and when Save as app shows.
extension AppModelTests {
    func appsModel(paths: PathSource? = nil) async -> AppModel {
        MockApps.testing = true
        MockApps.reset()
        addTeardownBlock { @MainActor in
            MockApps.testing = false
            MockApps.reset()
            MockSocket.uiSent = [:]
            MockSocket.uiOwner = nil
        }
        let model = model(paths: paths)
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return model
    }

    func testTheInUseRowOpensTheAppsPageInTheViewerWithTheChatItsRouteNames() async throws {
        let model = await appsModel()
        model.openUiPage("apps", "apps")
        let key = AppModel.uiKey("apps", "apps")
        _ = await wait { model.uiPages[key]?.data != nil }
        let row = try XCTUnwrap(model.uiPages[key]?.data?.nodes["u:\(MockApps.instance)"])
        let on = try XCTUnwrap(UiOn(row["on"]))
        XCTAssertTrue(model.follow(on, plugin: "apps"))
        XCTAssertEqual(model.pageViewAsk, PageView(page: MockApps.instance, topic: MockApps.instanceChat))
        // Never sent in its chat, the page has no chat of its own: opened from the route's, it is that one's.
        let opened = try await model.openPage(named: MockApps.instance, from: MockApps.instanceChat).get()
        XCTAssertEqual(opened.blob, MockApps.pages[MockApps.instance]?.blob)
        XCTAssertEqual(opened.topic, MockApps.instanceChat)
        let alone = try await model.openPage(named: MockApps.instance).get()
        XCTAssertNil(alone.topic)
        guard case .failure = await model.openPage(named: "no-such-page") else { return XCTFail("a missing page opened") }
    }

    func testAPageItsChatHasNotLeavesTheViewerAndOpensAsAnyOtherLink() async throws {
        let model = await appsModel()
        MockApps.notShown = ["t-coach": [MockApps.instance]]
        defer { MockApps.notShown = [:] }
        let link = try XCTUnwrap(URL(string: "https://mock.invalid/?page=\(MockApps.instance)"))
        var left: [URL] = []
        XCTAssertTrue(model.openOwnPage(link, from: "t-coach"))
        let asked = await wait { model.pageViewAsk != nil }
        XCTAssertTrue(asked)
        let view = try XCTUnwrap(model.pageViewAsk)
        let refused = await model.openViewed(view) { left.append($0) }
        XCTAssertNil(refused)
        XCTAssertNil(model.pageViewAsk)
        XCTAssertEqual(left, [link])
        XCTAssertTrue(model.refusals.isEmpty)
        // With no link to leave to the system, the viewer says why.
        guard case .failure(let failure)? = await model.openViewed(PageView(page: MockApps.instance, topic: "t-coach")) else {
            return XCTFail("the page opened")
        }
        XCTAssertTrue(failure.notShown)
        // From a chat that has it, it opens there.
        let opened = await model.openViewed(PageView(page: MockApps.instance, topic: "t-running", link: link)) { left.append($0) }
        XCTAssertEqual(try opened?.get().topic, "t-running")
        XCTAssertEqual(left.count, 1)
    }

    func testAShownPageHearsTheAgentsRewriteAndStopsWhenItGoes() async throws {
        let model = await appsModel()
        let blob = try XCTUnwrap(MockApps.pages[MockApps.instance]?.blob)
        var heard: [JSON] = []
        let id = model.watchPageState(MockApps.instance, blob: blob) { heard.append($0) }
        let followed = await wait { MockApps.watched.contains(MockApps.instance) }
        XCTAssertTrue(followed, "watched once shown")
        MockApps.rewrite(MockApps.instance, MockApps.newSession())
        let got = await wait { heard.last?["title"] == "Legs" }
        XCTAssertTrue(got, "page_state reached the page: \(heard)")
        // A second view of the page here hears this one's save; the saver does not.
        var other: [JSON] = []
        let second = model.watchPageState(MockApps.instance, blob: blob) { other.append($0) }
        model.pageSaved(MockApps.instance, value: ["saved": true], from: id)
        XCTAssertEqual(other.last, ["saved": true])
        XCTAssertEqual(heard.count, 1, "the saver never hears its own save")
        model.unwatchPageState(MockApps.instance, second)
        XCTAssertTrue(MockApps.watched.contains(MockApps.instance), "still shown once")
        model.unwatchPageState(MockApps.instance, id)
        let gone = await wait { !MockApps.watched.contains(MockApps.instance) }
        XCTAssertTrue(gone, "unwatched once the last view went: \(MockApps.watches)")
    }

    func testAFollowedPageIsWatchedAgainAfterAReconnectAndHearsWhatChangedMeanwhile() async throws {
        let paths = FakePaths()
        let model = await appsModel(paths: paths)
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["en0"]))
        let blob = try XCTUnwrap(MockApps.pages[MockApps.instance]?.blob)
        var heard: [JSON] = []
        _ = model.watchPageState(MockApps.instance, blob: blob) { heard.append($0) }
        _ = await wait { MockApps.watched.contains(MockApps.instance) }
        let first = try XCTUnwrap(MockSocket.live)
        // Written while the link is changing: no page_state reaches the old connection.
        MockApps.watched = []
        MockSocket.pageState[MockApps.instance] = MockApps.newSession()
        paths.changed?(NetworkPath(satisfied: true, interfaces: ["pdp_ip0"]))
        let back = await wait { MockSocket.live !== first && model.isOnline && heard.last?["title"] == "Legs" }
        XCTAssertTrue(back, "watched again on the new connection, the changed state passed on: \(MockApps.watches)")
        XCTAssertEqual(MockApps.watches.filter { $0 == "watch \(MockApps.instance)" }.count, 2)
    }

    func testAPreviewNeitherSendsNorSaves() async throws {
        let model = await appsModel()
        let page = PageRef(blob: try XCTUnwrap(MockApps.pages[MockApps.preview]?.blob), title: "Gym log", page: MockApps.preview)
        let bridge = PageBridge(model: model, topic: nil, page: page, preview: true)
        bridge.gesture()
        let saved = await bridge.receive(["vendetta": "save", "id": "1", "value": "{}"])
        XCTAssertEqual(saved, .init(id: "1", ok: false, message: "This is a preview: saving is off"))
        let sent = await bridge.receive(["vendetta": "send", "id": "2", "text": "Session done"])
        XCTAssertEqual(sent, .init(id: "2", ok: false, message: "This is a preview: sending is off"))
        // Loading still reads its starting state.
        let loaded = await bridge.receive(["vendetta": "load", "id": "3"])
        XCTAssertEqual(loaded?.ok, true)
        XCTAssertNotNil(loaded?.value?["exercises"].array)
    }

    func testSaveAsAppShowsOnceTheAppsPageSaysThePageIsNoAppInUse() async throws {
        let model = await appsModel()
        _ = await wait { model.appsNavPage == "apps" }
        XCTAssertNil(model.isAppInstance("2026-10-31-training-log"), "unknown until the Apps page comes")
        model.openUiPage("apps", "apps")
        _ = await wait { model.uiPages[AppModel.uiKey("apps", "apps")]?.data != nil }
        XCTAssertEqual(model.isAppInstance(MockApps.instance), true)
        XCTAssertEqual(model.isAppInstance("2026-10-31-training-log"), false)
        model.saveAsApp(page: "2026-10-31-training-log", title: "Training log", topic: "t-coach")
        let draft = PageView.saveAsAppDraft(title: "Training log", page: "2026-10-31-training-log")
        XCTAssertTrue(model.draft("t-coach").hasSuffix(draft), model.draft("t-coach"))
        XCTAssertEqual(model.draftForward?.topic, ChatState.key("t-coach"), "the composer takes it, unsent")
    }

    func testEveryOfficialAppHasAPreviewItsTileNamesOpenedAndFetchedWithItsPreviewState() async throws {
        let model = await appsModel()
        model.openUiPage("apps", "apps")
        let key = AppModel.uiKey("apps", "apps")
        _ = await wait { model.uiPages[key]?.data != nil }
        let page = try XCTUnwrap(model.uiPages[key]?.data)
        let nodes = page.nodes
        let tile = try XCTUnwrap(nodes["a:vendetta/gym-log"])
        let preview = try XCTUnwrap(UiPagePreview.media(of: tile, in: page))
        XCTAssertEqual(preview.page, "preview-vendetta-gym-log")
        XCTAssertEqual(preview.aspect, 4.0 / 3.0, accuracy: 0.001)
        XCTAssertEqual(preview.label, "Gym log preview")
        XCTAssertEqual(MockAppPages.ids.count, 14)
        for id in MockAppPages.ids {
            let opened = try await model.openPage(named: MockApps.previewPage(id)).get()
            let fetched = try XCTUnwrap(MockApps.fetch(opened.blob))
            let html = String(decoding: Data(base64Encoded: fetched["data"].string ?? "") ?? Data(), as: UTF8.self)
            XCTAssertTrue(html.contains("<title"), id)
            XCTAssertFalse(html.contains("<script src="), "\(id) is assembled")
        }
        // A preview shows its app in use where the app names a preview state.
        let meals = MockSocket.pageState[MockApps.previewPage("meal-log")]
        XCTAssertNotNil(meals?["log"]["eaten"]["oats"].bool, "\(String(describing: meals?["log"]))")
    }

    @MainActor
    func testAPreviewsPictureIsKeptByItsBlobShapeLightAndDarkApart() {
        let pictures = PreviewPictures()
        let image = UIImage()
        let card = 4.0 / 3.0, phone = 390.0 / 844.0
        XCTAssertNil(pictures.image(page: "preview-vendetta-table", aspect: card, dark: false))
        pictures.took(image, page: "preview-vendetta-table", blob: "b1", aspect: card, dark: false, complete: true)
        XCTAssertTrue(pictures.image(page: "preview-vendetta-table", aspect: card, dark: false) === image)
        XCTAssertNil(pictures.image(page: "preview-vendetta-table", aspect: card, dark: true), "dark is drawn on its own")
        // A picture is cut to its box: a box of another shape draws its own.
        XCTAssertNil(pictures.image(page: "preview-vendetta-table", aspect: phone, dark: false), "another shape is drawn on its own")
        XCTAssertTrue(pictures.image(blob: "b1", aspect: card, dark: false) === image)
        // The page published again: its new blob has no picture yet.
        XCTAssertNil(pictures.image(blob: "b2", aspect: card, dark: false))
    }

    /// A picture taken before its page had the state it asked for (a slow phone, the cut-off)
    /// shows once and is not kept, so the card draws again when it next appears; after
    /// `tries` blank pictures this session the card keeps its icon. One with its state is kept.
    func testABlankPreviewPictureIsNotKeptAndGivesUpAfterAFewTries() {
        let pictures = PreviewPictures()
        let image = UIImage()
        let page = "preview-vendetta-checklist"
        for n in 1...PreviewPictures.tries {
            XCTAssertFalse(pictures.givenUp(page: page, dark: false), "try \(n) still draws")
            pictures.took(image, page: page, blob: "b1", aspect: 1, dark: false, complete: false)
            XCTAssertNil(pictures.image(page: page, aspect: 1, dark: false), "a blank picture is not kept")
            XCTAssertNil(pictures.image(blob: "b1", aspect: 1, dark: false))
        }
        XCTAssertTrue(pictures.givenUp(page: page, dark: false), "then the icon")
        XCTAssertFalse(pictures.givenUp(page: page, dark: true), "dark draws on its own")
        XCTAssertFalse(pictures.givenUp(page: "preview-vendetta-board", dark: false))
        // A whole picture after all: kept, and the blank tries forgotten.
        pictures.took(image, page: page, blob: "b1", aspect: 1, dark: false, complete: true)
        XCTAssertTrue(pictures.image(page: page, aspect: 1, dark: false) === image)
        XCTAssertFalse(pictures.givenUp(page: page, dark: false))
    }

    /// The rules keeping a page offline compile: WebKit's rule expressions have no
    /// alternation, and a list that fails to compile leaves the page unblocked.
    @MainActor
    func testThePagesOfflineRulesCompile() async throws {
        // isim compiles the rules in its web engine, which its releases do not ship.
        if ProcessInfo.processInfo.environment["VENDETTA_ISIM_NO_WEB_ENGINE"] != nil {
            throw XCTSkip("isim has no web engine to compile the rules: build isim-webkit (docs/dev/apps-ios-checks.md)")
        }
        let compiled = await withCheckedContinuation { (done: CheckedContinuation<(WKContentRuleList?, Error?), Never>) in
            WKContentRuleListStore.default().compileContentRuleList(
                forIdentifier: "vendetta-offline-test", encodedContentRuleList: PageWebView.offline
            ) { list, error in done.resume(returning: (list, error)) }
        }
        XCTAssertNil(compiled.1)
        XCTAssertNotNil(compiled.0)
    }
}
