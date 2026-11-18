import VendettaKit
import XCTest

@testable import Vendetta

/// A secret request card's words, from the wire shape messaging sends.
final class SecretWordsTests: XCTestCase {
    func card(_ json: String) throws -> WireSecretCard {
        try JSONDecoder().decode(WireSecretCard.self, from: Data(json.utf8))
    }

    func testAReadNamesWhoAsksForWhatAndWhere() throws {
        let read = try card(
            """
            {"request": "r1", "access": "read", "expires_ms": 600000,
             "requester": {"kind": "agent", "name": "Release", "provider": "omp", "project": "vendetta", "machine": "build"},
             "items": [{"reference": "pass://Agents/GitHub PAT/password", "provider": "Proton Pass", "vault": "Agents",
                        "title": "GitHub PAT", "kind": "login", "field": "password"}],
             "reason": "publish v1.2", "command": "gh release create v1.2",
             "choices": [{"scope": "session", "label": "This session", "data": "k:r1:session"}], "deny": "k:r1:deny"}
            """)
        XCTAssertEqual(SecretWords.what(read), "GitHub PAT")
        XCTAssertEqual(SecretWords.verb(read), "asks for")
        XCTAssertEqual(SecretWords.provider(read), "Proton Pass")
        XCTAssertEqual(SecretWords.requester(read.requester), "OMP · vendetta · in build")
        XCTAssertEqual(SecretWords.item(try XCTUnwrap(read.items?.first)), "password · Agents · Proton Pass")
    }

    func testSeveralItemsAreCountedAndOneItemsFieldsNamedOnce() throws {
        func items(_ titles: [String]) throws -> WireSecretCard {
            let list = titles.map {
                #"{"reference": "pass://A/\#($0)/f", "provider": "Proton Pass", "vault": "A", "title": "\#($0)", "kind": "login", "field": "f"}"#
            }
            return try card(
                #"{"request": "r", "access": "read", "expires_ms": 1, "requester": {"kind": "agent", "name": "R"}, "items": [\#(list.joined(separator: ","))], "choices": [], "deny": "d"}"#
            )
        }
        XCTAssertEqual(SecretWords.what(try items(["npm", "GitHub PAT"])), "2 secrets")
        XCTAssertEqual(SecretWords.what(try items(["npm", "npm"])), "npm")
        XCTAssertEqual(SecretWords.what(try items([])), "a secret")
    }

    func testASaveNamesItsItemAndFields() throws {
        let save = try card(
            """
            {"request": "r2", "access": "save", "expires_ms": 1, "requester": {"kind": "agent", "name": "Publish", "person": "Ana"},
             "save": {"provider": "Proton Pass", "title": "Cloudflare deploy", "fields": ["password", "username"], "vault": "v1",
                      "vaults": [{"id": "v1", "name": "Agents", "data": "k:r2:v:0"}]},
             "choices": [], "deny": "k:r2:deny"}
            """)
        XCTAssertEqual(SecretWords.what(save), "Cloudflare deploy")
        XCTAssertEqual(SecretWords.verb(save), "asks to save")
        XCTAssertEqual(SecretWords.save(try XCTUnwrap(save.save)), "password, username · Proton Pass")
        XCTAssertEqual(SecretWords.requester(save.requester), "Ana's agent")
    }

    func testHowItEndedAndHowLongItWaits() {
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .allowed, scope: .session, vault: nil)), "Allowed · this session")
        XCTAssertEqual(SecretWords.outcome(WireSecretDecision(state: .allowed, scope: .once, vault: "Work")), "Allowed · once · to Work")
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
            MockSocket.secretVaults = [:]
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
        XCTAssertEqual(cards.map { $0.secret?.decision?.state }, [.expired, .denied, .allowed, nil, nil])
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
        XCTAssertEqual(now.secret?.decision.map(SecretWords.outcome), "Allowed · once")
    }

    /// A save's vault picker presses the vault's button: the card then names
    /// it, and the save goes there once allowed.
    func testASavesVaultIsPickedBeforeAllowing() async throws {
        let model = await secretsModel()
        let open = try XCTUnwrap(model.state.messages["t-approval"]?.first { $0.secret?.request == "r-cf" })
        let save = try XCTUnwrap(open.secret?.save)
        XCTAssertEqual(save.vault, "v-agents")
        XCTAssertEqual(open.buttons.first?.map(\.text), ["✓ Agents", "Work"])
        let work = try XCTUnwrap(open.buttons.flatMap { $0 }.first { $0.data == save.vaults[1].data })
        model.press(work, on: open)
        let picked = await wait { model.state.find("t-approval", id: open.id)?.secret?.save?.vault == "v-work" }
        XCTAssertTrue(picked)
        let now = try XCTUnwrap(model.state.find("t-approval", id: open.id))
        let session = try XCTUnwrap(now.buttons.flatMap { $0 }.first { $0.data == now.secret?.choices.first?.data })
        model.press(session, on: now)
        let saved = await wait { model.state.find("t-approval", id: open.id)?.secret?.decision?.vault == "Work" }
        XCTAssertTrue(saved)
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
            "head", "confirm", "providers", "vaults", "saves", "free", "grants", "approvals", "activity",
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
}
