import VendettaKit
import XCTest

@testable import Vendetta

/// A secret request card's words, from the wire shape messaging sends.
final class SecretWordsTests: XCTestCase {
    /// Text set in its own direction, as the card isolates what agents and managers write.
    func iso(_ text: String) -> String { "\u{2068}" + text + "\u{2069}" }

    /// The harness the requests name, as a snapshot lists it.
    let harnesses = [WireHarness(id: "omp", name: "OMP", logo: nil, capabilities: [], efforts: [], launchable: true, running: true)]

    func card(_ json: String) throws -> WireSecretCard {
        try JSONDecoder().decode(WireSecretCard.self, from: Data(json.utf8))
    }

    func testAReadNamesWhoAsksForWhatAndWhere() throws {
        KnownHarnesses.current = harnesses
        defer { KnownHarnesses.current = [] }
        let read = try card(
            """
            {"request": "r1", "access": "read", "expires_ms": 600000,
             "requester": {"name": "Release", "provider": "omp", "project": "vendetta", "sandbox": "build"},
             "items": [{"reference": "pass://Agents/GitHub PAT/password", "provider": "Proton Pass", "vault": "Agents",
                        "title": "GitHub PAT", "kind": "login", "field": "password"}],
             "reason": "publish v1.2", "command": "gh release create v1.2",
             "choices": [{"scope": "session", "label": "This session", "data": "k:r1:session"}], "deny": "k:r1:deny"}
            """)
        XCTAssertEqual(SecretWords.what(read), iso("GitHub PAT"))
        XCTAssertEqual(SecretWords.verb(read), "asks for")
        XCTAssertEqual(SecretWords.agent(read.requester), "“\(iso("Release"))”")
        XCTAssertEqual(SecretWords.provider(read), iso("Proton Pass"))
        XCTAssertEqual(SecretWords.requester(read.requester), "\(iso("OMP")) · \(iso("vendetta")) · in \(iso("build"))")
        XCTAssertEqual(SecretWords.item(try XCTUnwrap(read.items?.first)), "\(iso("password")) · \(iso("Agents")) · \(iso("Proton Pass"))")
        let always = SecretWords.always(read)
        XCTAssertEqual(always.title, "Always allow \(iso("GitHub PAT"))?")
        XCTAssertEqual(always.message, "Every agent of \(iso("vendetta")) reads it without asking until you remove it in Settings → Secrets.")
    }

    func testSeveralItemsAreCountedAndOneItemsFieldsNamedOnce() throws {
        func items(_ titles: [String]) throws -> WireSecretCard {
            let list = titles.map {
                #"{"reference": "pass://A/\#($0)/f", "provider": "Proton Pass", "vault": "A", "title": "\#($0)", "kind": "login", "field": "f"}"#
            }
            return try card(
                #"{"request": "r", "access": "read", "expires_ms": 1, "requester": {"name": "R"}, "items": [\#(list.joined(separator: ","))], "choices": [], "deny": "d"}"#
            )
        }
        XCTAssertEqual(SecretWords.what(try items(["npm", "GitHub PAT"])), "2 secrets")
        XCTAssertEqual(SecretWords.what(try items(["npm", "npm"])), iso("npm"))
        XCTAssertEqual(SecretWords.what(try items([])), "a secret")
    }

    func testASaveNamesItsItemAndFields() throws {
        let save = try card(
            """
            {"request": "r2", "access": "save", "expires_ms": 1, "requester": {"name": "Publish", "person": "Ana"},
             "save": {"provider": "Proton Pass", "title": "Cloudflare deploy", "fields": ["password", "username"], "vault": "v1",
                      "vaults": [{"id": "v1", "name": "Agents"}]},
             "choices": [], "deny": "k:r2:deny"}
            """)
        XCTAssertEqual(SecretWords.what(save), iso("Cloudflare deploy"))
        XCTAssertEqual(SecretWords.verb(save), "asks to save")
        XCTAssertEqual(SecretWords.save(try XCTUnwrap(save.save)), "\(iso("password")), \(iso("username")) · \(iso("Proton Pass"))")
        XCTAssertEqual(SecretWords.requester(save.requester), "\(iso("Ana"))'s agent")
        XCTAssertEqual(SecretWords.always(save).message.contains("its project"), true)
    }

    /// An ask names its label as the agent's words and where it is typed;
    /// Send waits for something typed; a yes reads "Sent".
    func testAnAskQuotesItsLabelAndWaitsForAValue() throws {
        let ask = try card(
            """
            {"request": "r4", "access": "ask", "expires_ms": 1, "requester": {"name": "Release"},
             "ask": {"label": "GitHub 2FA code", "origin": "https://github.com"},
             "choices": [{"scope": "once", "label": "Send", "data": "k:r4:once"}], "deny": "k:r4:deny"}
            """)
        XCTAssertEqual(SecretWords.verb(ask), "asks you for")
        XCTAssertEqual(SecretWords.what(ask), "“\(iso("GitHub 2FA code"))”")
        XCTAssertEqual(SecretWords.origin(try XCTUnwrap(ask.ask)), "To type into \(iso("https://github.com"))")
        XCTAssertNil(SecretWords.origin(WireSecretAsk(label: "PIN", origin: nil)))
        XCTAssertFalse(SecretCardView.ready(ask, typed: ""))
        XCTAssertTrue(SecretCardView.ready(ask, typed: "1"))
        let sent = WireSecretDecision(state: .allowed, scope: .once, vault: nil)
        XCTAssertEqual(SecretWords.outcome(sent, access: .ask), "Sent")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .denied, scope: nil, vault: nil), access: .ask), "Denied")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .expired, scope: nil, vault: nil), access: .ask), "Expired")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .closed, scope: nil, vault: nil), access: .ask), "Closed")
    }

    /// A confirmation asks about config's secrets; a yes reads "Confirmed".
    func testAConfirmationNamesConfigsSecrets() throws {
        let confirm = try card(
            """
            {"request": "r5", "access": "confirm", "expires_ms": 1, "requester": {"name": "Release"},
             "confirm": {"title": "config's secrets", "changes": [{"title": "Proton Pass: see Agents", "detail": "Agents may ask for its items"}]},
             "choices": [{"scope": "once", "label": "Confirm", "data": "k:r5:once"}], "deny": "k:r5:deny"}
            """)
        XCTAssertEqual(SecretWords.verb(confirm), "asks you to confirm")
        XCTAssertEqual(SecretWords.what(confirm), "config's secrets")
        XCTAssertEqual(SecretWords.provider(confirm), "Config")
        XCTAssertEqual(confirm.confirm?.changes.map(\.title), ["Proton Pass: see Agents"])
        XCTAssertTrue(SecretCardView.ready(confirm, typed: ""))
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .allowed, scope: .once, vault: nil), access: .confirm), "Confirmed")
    }

    /// agents_may's confirmation names what it confirms in the server's words.
    func testAConfirmationOfAgentsMayNamesIt() throws {
        let confirm = try card(
            """
            {"request": "r6", "access": "confirm", "expires_ms": 1, "requester": {"name": "Release"},
             "confirm": {"title": "what agents may do in your place", "changes": [{"title": "trust_project (new)", "detail": "agents can trust a project's vendetta.toml"}]},
             "choices": [{"scope": "once", "label": "Confirm", "data": "k:r6:once"}], "deny": "k:r6:deny"}
            """)
        XCTAssertEqual(SecretWords.what(confirm), "what agents may do in your place")
        XCTAssertEqual(confirm.confirm?.changes.map(\.title), ["trust_project (new)"])
    }

    /// An agent's title, reason, or item can't hide characters or reorder the
    /// card's words: format characters go, and inline text keeps its own direction.
    func testAgentTextCannotHideOrReorderCharacters() throws {
        let spoof = "\u{202E}You\u{202C}\u{200B}\u{2066}\u{200D}\u{FEFF}\u{E0041}"
        XCTAssertEqual(SecretWords.plain(spoof), "You")
        XCTAssertEqual(SecretWords.isolated(spoof), iso("You"))
        XCTAssertEqual(SecretWords.plain("gh release create v1.2"), "gh release create v1.2")
        XCTAssertEqual(SecretWords.plain("שלום world"), "שלום world")
        let read = try card(
            """
            {"request": "r3", "access": "read", "expires_ms": 1, "requester": {"name": "\(spoof)"},
             "items": [{"reference": "pass://A/x/y", "provider": "Proton Pass", "vault": "A\\u200b",
                        "title": "Git\\u202eHub", "kind": "login", "field": "password"}],
             "choices": [], "deny": "d"}
            """)
        // The agent's title reads as the agent's, quoted, never as "You" alone.
        XCTAssertEqual(SecretWords.agent(read.requester), "“\(iso("You"))”")
        XCTAssertEqual(SecretWords.what(read), iso("GitHub"))
        XCTAssertEqual(SecretWords.item(try XCTUnwrap(read.items?.first)), "\(iso("password")) · \(iso("A")) · \(iso("Proton Pass"))")
        // Nothing the card shows of it holds a format character but the isolates it adds.
        let shown = [SecretWords.agent(read.requester), SecretWords.what(read), SecretWords.item(try XCTUnwrap(read.items?.first))]
        for text in shown {
            let formats = text.unicodeScalars.filter { $0.properties.generalCategory == .format }.map(\.value)
            XCTAssertTrue(formats.allSatisfy { $0 == 0x2068 || $0 == 0x2069 }, text)
        }
    }

    func testHowItEndedAndHowLongItWaits() {
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .allowed, scope: .session, vault: nil)), "Allowed · this session")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .allowed, scope: .once, vault: "Work")), "Allowed · once · to \(iso("Work"))")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .allowed, scope: .project, vault: nil)), "Allowed · project")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .allowed, scope: nil, vault: nil)), "Allowed")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .denied, scope: nil, vault: nil)), "Denied")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .expired, scope: nil, vault: nil)), "Expired")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .closed, scope: nil, vault: nil)), "Closed")
        let now = Date(timeIntervalSince1970: 1_000)
        XCTAssertEqual(SecretWords.left(1_000_000 + 9 * 60_000 + 1, now: now), "10 min left")
        XCTAssertEqual(SecretWords.left(1_000_000 + 60_000, now: now), "1 min left")
        XCTAssertEqual(SecretWords.left(1_000_000, now: now), "expiring")
    }
}

/// Deploy's secret requests in its chat and the worker's Secrets page, on the mock.
extension AppModelTests {
    func secretsModel() async -> AppModel {
        MockSecrets.testing = true
        MockSecrets.shared.reset()
        addTeardownBlock { @MainActor in
            MockSecrets.testing = false
            MockSecrets.shared.reset()
            MockSocket.secretDecisions = ["r-stripe": ["state": "expired"], "r-ssh": ["state": "denied"], "r-npm": ["state": "allowed", "scope": "session"]]
            MockSocket.uiSent = [:]
            MockSocket.uiOwner = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return model
    }

    /// The open read's choices and Deny are its buttons; a choice answers it
    /// once, in place: the buttons go, and the card says how it ended.
    func testASecretRequestIsACardAnsweredInPlace() async throws {
        let model = await secretsModel()
        let cards = (model.state.messages["t-approval"] ?? []).filter { $0.secret != nil }
        XCTAssertEqual(cards.map { $0.secret?.decision?.state }, [.expired, .denied, .allowed, nil, nil, nil, nil, nil])
        let open = try XCTUnwrap(cards.first { $0.secret?.request == "r-gh" })
        let card = try XCTUnwrap(open.secret)
        XCTAssertEqual(card.command, "gh release create v2.4.0 --notes-file CHANGELOG.md")
        XCTAssertEqual(card.choices.map(\.label), ["This session", "Once", "Project, 8 h", "Always"])
        // A settled card keeps no command.
        XCTAssertNil(cards.first { $0.secret?.request == "r-npm" }?.secret?.command)
        let once = try XCTUnwrap(open.buttons.flatMap { $0 }.first { $0.data == card.choices[1].data })
        model.press(once, on: open)
        let answered = await wait { model.state.find("t-approval", id: open.id)?.secret?.decision?.state == .allowed }
        XCTAssertTrue(answered)
        let now = try XCTUnwrap(model.state.find("t-approval", id: open.id))
        XCTAssertTrue(now.buttons.isEmpty)
        XCTAssertEqual(now.secret?.decision.map { SecretWords.outcome($0) }, "Allowed · once")
    }

    /// A save's vault is picked on the device and goes with the choice
    /// pressed; the card then says where it went.
    func testASavesChoiceCarriesThePickedVault() async throws {
        let model = await secretsModel()
        let open = try XCTUnwrap(model.state.messages["t-approval"]?.first { $0.secret?.request == "r-cf" })
        let save = try XCTUnwrap(open.secret?.save)
        XCTAssertEqual(save.vault, "v-agents")
        XCTAssertEqual(save.vaults.map(\.name), ["Agents", "Work"])
        XCTAssertEqual(open.buttons.map { $0.map(\.text) }, [["This session", "Once", "Project, 8 h"], ["Deny"]])
        let session = try XCTUnwrap(open.buttons.flatMap { $0 }.first { $0.data == open.secret?.choices.first?.data })
        model.press(session, on: open, vault: "v-work")
        let saved = await wait { model.state.find("t-approval", id: open.id)?.secret?.decision?.vault == "Work" }
        XCTAssertTrue(saved)
        XCTAssertTrue(model.state.find("t-approval", id: open.id)?.buttons.isEmpty == true)
    }

    /// An ask's Send carries the value typed, and the card settles as sent;
    /// a confirmation shows its changes, and its Deny carries none.
    func testAnAsksSendCarriesTheValueAndAConfirmationsDenyNone() async throws {
        let model = await secretsModel()
        let open = try XCTUnwrap(model.state.messages["t-approval"]?.first { $0.secret?.request == "r-otp" })
        let card = try XCTUnwrap(open.secret)
        XCTAssertEqual(card.ask?.label, "GitHub 2FA code")
        XCTAssertEqual(open.buttons.map { $0.map(\.text) }, [["Send"], ["Deny"]])
        let send = try XCTUnwrap(open.buttons.flatMap { $0 }.first { $0.data == card.choices.first?.data })
        // Send without a value is refused and leaves the card open.
        model.press(send, on: open)
        _ = await wait { MockSocket.presses.last?["data"].string == send.data }
        XCTAssertNil(MockSocket.presses.last?["value"].string)
        XCTAssertNil(model.state.find("t-approval", id: open.id)?.secret?.decision)
        model.press(send, on: open, value: "246810")
        let sent = await wait { model.state.find("t-approval", id: open.id)?.secret?.decision?.state == .allowed }
        XCTAssertTrue(sent)
        XCTAssertEqual(MockSocket.presses.last?["value"].string, "246810")
        let now = try XCTUnwrap(model.state.find("t-approval", id: open.id))
        XCTAssertTrue(now.buttons.isEmpty)
        XCTAssertEqual(now.secret.flatMap { card in card.decision.map { SecretWords.outcome($0, access: card.access) } }, "Sent")
        XCTAssertFalse(now.text.contains("246810"))

        // Deny on the confirmation carries no value and settles it.
        let confirm = try XCTUnwrap(model.state.messages["t-approval"]?.first { $0.secret?.request == "r-conf" })
        XCTAssertEqual(confirm.secret?.confirm?.changes.count, 2)
        XCTAssertEqual(confirm.buttons.map { $0.map(\.text) }, [["Confirm"], ["Deny"]])
        let deny = try XCTUnwrap(confirm.buttons.flatMap { $0 }.first { $0.data == confirm.secret?.deny })
        model.press(deny, on: confirm)
        let denied = await wait { model.state.find("t-approval", id: confirm.id)?.secret?.decision?.state == .denied }
        XCTAssertTrue(denied)
        XCTAssertNil(MockSocket.presses.last?["value"].string)
    }

    /// Settings lists the worker's Secrets with its badge; its page opens,
    /// and YOLO and Revoke change it through the page's actions.
    func testSettingsDrawsTheSecretsPage() async throws {
        let model = await secretsModel()
        let key = AppModel.uiKey("vendetta", "secrets")
        _ = await wait { !model.uiSlot("settings").isEmpty }
        let entry = try XCTUnwrap(model.uiSlot("settings").first)
        XCTAssertEqual(entry.label, "Secrets")
        XCTAssertEqual(entry.badge, 1)
        XCTAssertEqual(entry.on, .page("secrets"))
        model.openUiPage("vendetta", "secrets")
        defer { model.closeUiPage("vendetta", "secrets") }
        _ = await wait { model.uiPages[key]?.data != nil }
        let page = try XCTUnwrap(model.uiPages[key]?.data)
        XCTAssertEqual(page.nodes["top"]?["children"].array?.compactMap(\.string), [
            "head", "confirm", "providers", "credentials", "vaults", "saves", "free", "grants", "approvals", "activity",
        ])
        XCTAssertEqual(page.nodes["yolo"]?["value"], false)
        let flipped = await model.uiAction("vendetta", node: "yolo", page: "secrets")
        XCTAssertTrue(flipped)
        let on = await wait { model.uiPages[key]?.data?.nodes["yolo"]?["value"] == true }
        XCTAssertTrue(on)
        let revoke = await model.uiAction("vendetta", node: "grant:g-release", page: "secrets", item: 0, choice: 0)
        XCTAssertTrue(revoke)
        let revoked = await wait { model.uiPages[key]?.data?.nodes["grant:g-release"] == nil }
        XCTAssertTrue(revoked)
        let confirm = await model.uiAction("vendetta", node: "confirm:button", page: "secrets", choice: 0)
        XCTAssertTrue(confirm)
        let confirmed = await wait { model.uiSlot("settings").first?.badge == 0 }
        XCTAssertTrue(confirmed)
    }

    /// Shared settings: each row says where its value comes from; Override here
    /// makes the coordinator's value this worker's, Reset to shared undoes it.
    func testSettingsRowsSayWhereTheirValueComesFrom() async throws {
        let model = await secretsModel()
        let key = AppModel.uiKey("vendetta", "secrets")
        model.openUiPage("vendetta", "secrets")
        defer { model.closeUiPage("vendetta", "secrets") }
        _ = await wait { model.uiPages[key]?.data != nil }
        func row(_ node: String) -> UiToggleRow? { model.uiPages[key]?.data?.nodes[node].map(UiToggleRow.init) }
        XCTAssertNil(row("yolo")?.sourceLabel, "YOLO is this host's own")
        XCTAssertEqual(row("yolo")?.actions, [])
        XCTAssertEqual(row("approval:discord")?.sourceLabel, "From coordinator")
        XCTAssertEqual(row("approval:discord")?.actions.map(\.label), ["Override here"])
        XCTAssertEqual(row("approval:telegram")?.sourceLabel, "Set here")
        XCTAssertEqual(row("approval:telegram")?.actions.map(\.label), ["Reset to shared"])
        XCTAssertEqual(row("approval:telegram")?.value, true)

        let overridden = await model.uiAction("vendetta", node: "approval:discord", page: "secrets", item: 0)
        XCTAssertTrue(overridden)
        let here = await wait { row("approval:discord")?.sourceLabel == "Set here" }
        XCTAssertTrue(here)
        XCTAssertEqual(row("approval:discord")?.actions.map(\.label), ["Reset to shared"])
        let reset = await model.uiAction("vendetta", node: "approval:telegram", page: "secrets", item: 0)
        XCTAssertTrue(reset)
        // The shared value applies again: Telegram's own "on" gives way to the coordinator's "off".
        let shared = await wait {
            row("approval:telegram")?.sourceLabel == "From coordinator" && row("approval:telegram")?.value == false
        }
        XCTAssertTrue(shared)
        XCTAssertEqual(MockSecrets.shared.calls.suffix(2), ["override_here", "reset_to_shared"])
    }
}
