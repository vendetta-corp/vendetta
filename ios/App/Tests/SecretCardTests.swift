import VendettaKit
import XCTest

@testable import Vendetta

/// A secret request card's words, through the kit (cases: `fixtures/kit/secret_cards.json`).
final class SecretWordsTests: XCTestCase {
    /// Text set in its own direction, as the card isolates what agents and managers write.
    func iso(_ text: String) -> String { "\u{2068}" + text + "\u{2069}" }

    func card(_ json: String) throws -> WireSecretCard {
        try JSONDecoder().decode(WireSecretCard.self, from: Data(json.utf8))
    }

    func testAReadNamesWhoAsksForWhatAndWhere() throws {
        KnownHarnesses.current = [WireHarness(id: "omp", name: "OMP", logo: nil, capabilities: [], efforts: [], launchable: true, running: true)]
        defer { KnownHarnesses.current = [] }
        let words = try card(
            """
            {"request": "r1", "access": "read", "expires_ms": 600000,
             "requester": {"name": "Release", "provider": "omp", "project": "vendetta", "sandbox": "build"},
             "items": [{"reference": "pass://Agents/GitHub PAT/password", "provider": "Proton Pass", "vault": "Agents",
                        "title": "GitHub PAT", "kind": "login", "field": "password"}],
             "reason": "publish v1.2", "command": "gh release create v1.2",
             "choices": [{"scope": "session", "label": "This session", "data": "k:r1:session"}], "deny": "k:r1:deny"}
            """
        ).words
        XCTAssertEqual(words.what, iso("GitHub PAT"))
        XCTAssertEqual(words.agent, "“\(iso("Release"))”")
        XCTAssertEqual(words.requester, "\(iso("OMP")) · \(iso("vendetta")) · in \(iso("build"))")
        XCTAssertEqual(words.items.map(\.words), ["\(iso("password")) · \(iso("Agents")) · \(iso("Proton Pass"))"])
        XCTAssertEqual(words.wordsLabel, "In the agent's words")
        XCTAssertNil(words.outcome)
    }

    /// An agent's title can't hide characters or reorder the card's words.
    func testAgentTextCannotHideOrReorderCharacters() {
        let spoof = "\u{202E}You\u{202C}\u{200B}\u{2066}\u{200D}\u{FEFF}\u{E0041}"
        XCTAssertEqual(secretPlain(text: spoof), "You")
        XCTAssertEqual(secretIsolated(text: spoof), iso("You"))
        XCTAssertEqual(secretTimeLeft(expiresMs: 1_060_000, nowMs: 1_000_000), "1 min left")
    }
}

/// Deploy's secret requests in its chat and the worker's Secrets page, on the mock.
extension AppModelTests {
    func secretsModel() async -> AppModel {
        MockSecrets.testing = true
        addTeardownBlock { @MainActor in
            MockSecrets.testing = false
            MockSocket.secretDecisions = ["r-stripe": ["state": "expired"], "r-ssh": ["state": "denied"], "r-npm": ["state": "allowed", "scope": "session"]]
            MockSocket.uiSent = [:]
            MockSocket.uiOwner = nil
        }
        let model = model()
        model.start()
        _ = await wait { model.isOnline && model.synced }
        return model
    }

    /// A cold start's first snapshot names its cards' harnesses as the
    /// snapshot lists them, not by their ids.
    func testAColdStartsCardsNameTheirHarnesses() async throws {
        KnownHarnesses.current = []
        let model = await secretsModel()
        let open = try XCTUnwrap(model.state.messages["t-approval"]?.first { $0.secret?.request == "r-gh" })
        let requester = try XCTUnwrap(open.secretWords.words?.requester)
        XCTAssertTrue(requester.hasPrefix("\u{2068}Codex\u{2069}"), requester)
    }

    /// The open read's choices and Deny are its buttons; a choice answers it
    /// once, in place: the buttons go, and the card says how it ended.
    func testASecretRequestIsACardAnsweredInPlace() async throws {
        let model = await secretsModel()
        let cards = (model.state.messages["t-approval"] ?? []).filter { $0.secret != nil }
        XCTAssertEqual(cards.map { $0.secret?.decision?.state }, [.expired, .denied, .allowed, nil, nil, nil, nil, nil, nil])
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
        XCTAssertEqual(now.secretWords.words?.outcome, "Allowed · once")
    }

    /// What waits in the computers' own settings has no chat: its card tops the Inbox, whose
    /// number counts it, and goes once answered.
    func testTheComputersOwnCardWaitsInTheInbox() async throws {
        let model = await secretsModel()
        let own = try XCTUnwrap(model.ownCards.first)
        XCTAssertEqual(model.ownCards.count, 1)
        XCTAssertNil(own.topic)
        let words = try XCTUnwrap(own.secretWords.words)
        XCTAssertEqual(words.lead, "")
        XCTAssertEqual(words.agent, "\u{2068}mac\u{2069} and \u{2068}box\u{2069}")
        XCTAssertEqual(words.verb, "ask you to confirm")
        XCTAssertEqual(own.secret?.left(now: .now), "")
        let asking = model.needsYou
        let yes = try XCTUnwrap(own.buttons.flatMap { $0 }.first { $0.data == own.secret?.choices.first?.data })
        model.press(yes, on: own)
        let gone = await wait { model.ownCards.isEmpty }
        XCTAssertTrue(gone)
        XCTAssertEqual(model.needsYou, asking - 1)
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
        XCTAssertEqual(now.secretWords.words?.outcome, "Sent")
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
}
