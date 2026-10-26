import XCTest

@testable import MuxscopeKit

func frame(_ text: String) -> JSON { try! JSON.parse(text) }

final class ChatStateTests: XCTestCase {
    let snapshot = """
        {"type":"snapshot","epoch":"e1","seq":5,"device":"d1","personal_hub":true,
         "groups":[{"id":"g1","name":"muxscope"},{"id":"g2","name":"shop"}],
         "topics":[
           {"id":"t1","name":"muxscope / tests","state":"running","group":"g1","master":false,"read":"0"},
           {"id":"t2","name":"muxscope / docs","state":"approval","group":"g1","master":false,"read":"0"},
           {"id":"t3","name":"shop / cart","state":"idle","group":"g2","master":false,"read":"0"},
           {"id":"tm","name":"Master","state":"idle","group":"g9","master":true,"read":"0"}],
         "messages":[
           {"id":"100","topic":"t1","from":"agent","ts":1000,"kind":"text","text":"**Hello** world","format":"markdown"},
           {"id":"200","topic":"t3","from":"agent","ts":3000,"kind":"text","text":"cart done","format":"plain"}],
         "root_read":"0"}
        """

    func loaded() -> ChatState {
        var state = ChatState()
        XCTAssertEqual(state.apply(frame(snapshot)), [.resynced])
        return state
    }

    func testSnapshotBuildsTreeWithMasterFirstAndAttentionSorted() {
        let state = loaded()
        let tree = state.tree()
        XCTAssertEqual(tree.master?.id, "tm")
        XCTAssertEqual(tree.sections.map(\.title), ["shop", "muxscope"])
        XCTAssertEqual(tree.sections[1].topics.map(\.id), ["t2", "t1"])
        XCTAssertEqual(state.displayName("t1"), "tests")
        XCTAssertTrue(state.personalHub)
        XCTAssertEqual(state.tree(filter: "cart").sections.map(\.title), ["shop"])
    }

    func testExitedChatsCanBeLeftOut() {
        var state = loaded()
        state.topics["t3"]?.state = .exited
        state.topics["t1"]?.state = .exited
        XCTAssertEqual(state.tree().sections.flatMap(\.topics).count, 3)
        let live = state.tree(exited: false)
        XCTAssertEqual(live.sections.map(\.title), ["muxscope"], "a project with only exited chats goes too")
        XCTAssertEqual(live.sections[0].topics.map(\.id), ["t2"])
        XCTAssertEqual(live.master?.id, "tm")
    }

    func testEventsAdvanceSequenceAndIgnoreReplays() {
        var state = loaded()
        let event = #"{"type":"message","seq":6,"message":{"id":"300","topic":"t1","from":"agent","ts":4000,"text":"next"}}"#
        let effects = state.apply(frame(event))
        XCTAssertEqual(effects.count, 1)
        XCTAssertEqual(state.seq, 6)
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["100", "300"])
        XCTAssertEqual(state.apply(frame(event)), [])
        XCTAssertEqual(state.messages["t1"]?.count, 2)
    }

    func testTranscriptHistoryIsReadAndYieldsToLiveCopies() {
        var state = loaded()
        let history = #"{"type":"message","seq":6,"message":{"id":"500","topic":"t1","from":"agent","ts":500,"text":"cart done","format":"markdown","history":true}}"#
        XCTAssertEqual(state.apply(frame(history)), [])
        XCTAssertEqual(state.unread("t1"), 1)
        XCTAssertTrue(state.find("t1", id: "500")?.isHistory == true)
        let prompt = #"{"type":"message","seq":7,"message":{"id":"400","topic":"t1","from":"owner","ts":400,"text":"Fix it","history":true}}"#
        _ = state.apply(frame(prompt))
        XCTAssertNil(state.find("t1", id: "400")?.delivery)
        // A live copy replaces its history twin, and a later history copy of a live message is dropped.
        _ = state.apply(frame(#"{"type":"message","seq":8,"message":{"id":"600","topic":"t1","from":"agent","ts":600,"text":"cart done "}}"#))
        XCTAssertNil(state.find("t1", id: "500"))
        _ = state.apply(frame(#"{"type":"message","seq":9,"message":{"id":"700","topic":"t1","from":"agent","ts":700,"text":"cart done","history":true}}"#))
        XCTAssertNil(state.find("t1", id: "700"))
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["100", "400", "600"])
        // A corrected history copy matching a live message retires its framed twin.
        _ = state.apply(frame(#"{"type":"message","seq":10,"message":{"id":"800","topic":"t1","from":"owner","ts":800,"text":"Look"}}"#))
        state.messages["t1"]?.append(Message(id: "900", topic: "t1", from: .owner, ts: 790, text: "Look\nAlbum member 2", history: true))
        _ = state.apply(frame(#"{"type":"message","seq":11,"message":{"id":"900","topic":"t1","from":"owner","ts":790,"text":"Look","history":true}}"#))
        XCTAssertNil(state.find("t1", id: "900"))
        _ = state.apply(frame(#"{"type":"message","seq":12,"message":{"id":"950","topic":"t1","from":"owner","ts":950,"text":"Messaging photo delivered as a private local image file (not a native attachment): x","history":true}}"#))
        XCTAssertNil(state.find("t1", id: "950"), "delivery notes never show")
        // The transcript records each response of a live progress message on its own.
        _ = state.apply(frame(#"{"type":"message","seq":13,"message":{"id":"960","topic":"t1","from":"agent","ts":960,"text":"Checking the list.\u2029Fix written.","format":"progress"}}"#))
        _ = state.apply(frame(#"{"type":"message","seq":14,"message":{"id":"961","topic":"t1","from":"agent","ts":961,"text":"Fix written.","history":true}}"#))
        XCTAssertNil(state.find("t1", id: "961"))
        _ = state.apply(frame(#"{"type":"message","seq":15,"message":{"id":"970","topic":"t1","from":"agent","ts":970,"text":"Deployed.","history":true}}"#))
        _ = state.apply(frame(#"{"type":"message","seq":16,"message":{"id":"980","topic":"t1","from":"agent","ts":980,"text":"Deployed.\u2029Checking again.","format":"progress"}}"#))
        XCTAssertNil(state.find("t1", id: "970"), "a progress message retires its history twins")
        XCTAssertNotNil(state.find("t1", id: "960"))
        XCTAssertNotNil(state.find("t1", id: "980"))
    }

    func testVoiceTranscriptsDecodePreviewAndSearch() {
        var state = loaded()
        _ = state.apply(frame(#"{"type":"message","seq":6,"message":{"id":"300","topic":"t1","from":"owner","ts":4000,"kind":"voice","text":"","blob":{"id":"b1","mime":"audio/mp4","size":3}}}"#))
        XCTAssertEqual(state.find("t1", id: "300")?.preview, "Voice message")
        _ = state.apply(frame(#"{"type":"edit","seq":7,"message":{"id":"300","topic":"t1","from":"owner","ts":4000,"kind":"voice","text":"","blob":{"id":"b1","mime":"audio/mp4","size":3},"transcript":"Fix the cache"}}"#))
        XCTAssertEqual(state.find("t1", id: "300")?.transcript, "Fix the cache")
        XCTAssertEqual(state.find("t1", id: "300")?.preview, "🎤 Fix the cache")
        XCTAssertEqual(state.search("cache").map(\.message.id), ["300"])
        // The agent's transcript records the voice note as its transcription: one bubble, not two.
        _ = state.apply(frame(#"{"type":"message","seq":8,"message":{"id":"400","topic":"t1","from":"owner","ts":4001,"text":"Fix the cache ","history":true}}"#))
        XCTAssertNil(state.find("t1", id: "400"))
        _ = state.apply(frame(#"{"type":"message","seq":9,"message":{"id":"500","topic":"t1","from":"owner","ts":5000,"text":"Ship it","history":true}}"#))
        _ = state.apply(frame(#"{"type":"edit","seq":10,"message":{"id":"310","topic":"t1","from":"owner","ts":4990,"kind":"voice","text":"","blob":{"id":"b2","mime":"audio/mp4","size":3},"transcript":"Ship it"}}"#))
        XCTAssertNil(state.find("t1", id: "500"), "a transcribed voice note retires its history twin")
        XCTAssertNotNil(state.find("t1", id: "310"))
    }

    func testTitlesDropProviderTerminalMarkers() {
        func topic(_ name: String) -> Topic {
            Topic(json: frame(#"{"id":"t","name":"\#(name)","state":"idle"}"#))!
        }
        XCTAssertEqual(topic("✳ Native iOS app").title(in: nil), "Native iOS app")
        XCTAssertEqual(topic("muxscope / ⠐ Fix tests").title(in: "muxscope"), "Fix tests")
        XCTAssertEqual(topic("🚘AUDI: Search").title(in: nil), "🚘AUDI: Search")
        XCTAssertEqual(topic("xdealer / \u{F010B} AUDI: Search").title(in: "xdealer"), "AUDI: Search")
        XCTAssertEqual(topic("* ").title(in: nil), "*")
    }

    func testBlankMessagesAreDroppedAndBlankEditsRemove() {
        var state = loaded()
        let blank = #"{"type":"message","seq":6,"message":{"id":"300","topic":"t1","from":"agent","ts":4000,"text":"","format":"markdown"}}"#
        XCTAssertEqual(state.apply(frame(blank)), [])
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["100"])
        XCTAssertEqual(state.unread("t1"), 1)
        _ = state.apply(frame(#"{"type":"edit","seq":7,"message":{"id":"100","topic":"t1","from":"agent","ts":1000,"text":" ","format":"markdown"}}"#))
        XCTAssertNil(state.messages["t1"])
        XCTAssertNil(state.latest("t1"))
    }

    func testTopicStateRenameAndDeletion() {
        var state = loaded()
        _ = state.apply(frame(#"{"type":"topic","seq":6,"topic":{"id":"t1","name":"muxscope / tests","state":"question","group":"g1"}}"#))
        XCTAssertEqual(state.topics["t1"]?.state, .question)
        _ = state.apply(frame(#"{"type":"topic_deleted","seq":7,"topic":"t1"}"#))
        XCTAssertNil(state.topics["t1"])
        XCTAssertNil(state.messages["t1"])
    }

    func testOutgoingLifecycleFromSendingToAccepted() {
        var state = loaded()
        state.addOutgoing(clientId: "c1", topic: "t1", text: "hi", now: Date(timeIntervalSince1970: 5))
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .sending)
        _ = state.apply(frame(#"{"type":"sent","client_id":"c1","id":"400"}"#))
        XCTAssertEqual(state.messages["t1"]?.last?.id, "400")
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .queued)
        _ = state.apply(frame(#"{"type":"message","seq":6,"message":{"id":"400","topic":"t1","from":"owner","ts":5000,"text":"hi","client_id":"c1"}}"#))
        _ = state.apply(frame(#"{"type":"delivered","seq":7,"id":"400"}"#))
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .delivered)
        _ = state.apply(frame(#"{"type":"outcome","seq":8,"topic":"t1","id":"400","outcome":"accepted"}"#))
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .accepted)
        // A late replay of the owner echo never downgrades delivery.
        state.upsert(Message(json: frame(#"{"id":"400","topic":"t1","from":"owner","ts":5000,"text":"hi","client_id":"c1"}"#))!)
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .accepted)
        XCTAssertEqual(state.messages["t1"]?.filter { $0.from == .owner }.count, 1)
    }

    func testEchoBeforeSentReplacesThePlaceholder() {
        var state = loaded()
        state.addOutgoing(clientId: "c2", topic: "t1", text: "fast")
        _ = state.apply(frame(#"{"type":"message","seq":6,"message":{"id":"500","topic":"t1","from":"owner","ts":5000,"text":"fast","client_id":"c2"}}"#))
        _ = state.apply(frame(#"{"type":"sent","client_id":"c2","id":"500"}"#))
        XCTAssertEqual(state.messages["t1"]?.filter { $0.clientId == "c2" }.map(\.id), ["500"])
    }

    func testFailuresAreKeptForManualResend() {
        var state = loaded()
        state.addOutgoing(clientId: "c3", topic: "t1", text: "x")
        let effects = state.apply(frame(#"{"type":"send_failed","client_id":"c3","message":"Unknown topic"}"#))
        XCTAssertEqual(effects, [.sendFailed(clientId: "c3", message: "Unknown topic")])
        XCTAssertEqual(state.messages["t1"]?.last?.delivery, .failed)
        state.discard(clientId: "c3")
        XCTAssertNil(state.messages["t1"]?.first { $0.clientId == "c3" })
    }

    func testReadMarkersAndUnreadCounts() {
        var state = loaded()
        XCTAssertEqual(state.unread("t1"), 1)
        XCTAssertEqual(state.totalUnread, 2)
        XCTAssertEqual(state.markAllRead("t1"), 100)
        XCTAssertNil(state.markAllRead("t1"))
        XCTAssertEqual(state.unread("t1"), 0)
        _ = state.apply(frame(#"{"type":"read","seq":6,"topic":"t3","upto":"200"}"#))
        XCTAssertEqual(state.totalUnread, 0)
        // A resync never moves a read marker backwards.
        _ = state.apply(frame(snapshot))
        XCTAssertEqual(state.totalUnread, 0)
    }

    func testResyncMergesHistoryAndDropsDeletedTopics() {
        var state = loaded()
        let resync = """
            {"type":"snapshot","epoch":"e2","seq":1,"groups":[{"id":"g1","name":"muxscope"}],
             "topics":[{"id":"t1","name":"muxscope / tests","state":"idle","group":"g1"}],
             "messages":[{"id":"900","topic":"t1","from":"agent","ts":9000,"text":"after restart"}]}
            """
        _ = state.apply(frame(resync))
        XCTAssertEqual(state.epoch, "e2")
        XCTAssertEqual(state.seq, 1)
        XCTAssertEqual(state.messages["t1"]?.map(\.id), ["100", "900"])
        XCTAssertNil(state.messages["t3"])
        XCTAssertNil(state.topics["t2"])
    }

    func testEditsReplaceAndButtonsClear() {
        var state = loaded()
        _ = state.apply(frame(#"{"type":"message","seq":6,"message":{"id":"600","topic":"t1","from":"agent","ts":1,"text":"Delete?","buttons":[[{"text":"Yes","data":"x:1:yes"},{"text":"No","data":"x:1:no"}]]}}"#))
        XCTAssertTrue(state.find("t1", id: "600")!.hasChoices)
        _ = state.apply(frame(#"{"type":"buttons_cleared","seq":7,"topic":"t1","id":"600"}"#))
        XCTAssertFalse(state.find("t1", id: "600")!.hasChoices)
        _ = state.apply(frame(#"{"type":"edit","seq":8,"message":{"id":"600","topic":"t1","from":"agent","ts":1,"text":"Deleted","edited":2}}"#))
        XCTAssertEqual(state.find("t1", id: "600")?.text, "Deleted")
    }

    func testSearchFindsMessagesAcrossTopics() {
        let state = loaded()
        XCTAssertEqual(state.search("HELLO").map(\.topic), ["t1"])
        XCTAssertEqual(state.search("h"), [])
    }

    func testStatePersistsAsJSON() throws {
        var state = loaded()
        state.addOutgoing(clientId: "c9", topic: nil, text: "root")
        let data = try JSONEncoder().encode(state)
        XCTAssertEqual(try JSONDecoder().decode(ChatState.self, from: data), state)
    }

    func testPairedAndRefusedFrames() {
        var state = ChatState()
        XCTAssertEqual(
            state.apply(frame(#"{"type":"paired","device":"d","token":"tok"}"#)),
            [.paired(device: "d", token: "tok")])
        XCTAssertEqual(
            state.apply(frame(#"{"type":"error","code":"unauthorized","message":"revoked"}"#)),
            [.rejected(code: "unauthorized", message: "revoked")])
        XCTAssertEqual(
            state.apply(frame(#"{"type":"error","code":"request","request":"tasks","message":"no"}"#)),
            [.requestFailed(request: "tasks", message: "no")])
    }

    func testBlobsDecodeForImagesAndAlbums() {
        let image = Message(json: frame(#"{"id":"1","topic":"t1","from":"agent","ts":1,"kind":"image","text":"","blob":{"id":"b1","mime":"image/png","size":10,"width":40,"height":20}}"#))!
        XCTAssertEqual(image.blobs.first?.aspectRatio, 2)
        XCTAssertEqual(image.preview, "Photo")
        let album = Message(json: frame(#"{"id":"2","topic":"t1","from":"owner","ts":1,"kind":"album","text":"","blobs":[{"id":"a","mime":"image/jpeg","size":1},{"id":"b","mime":"image/jpeg","size":1}]}"#))!
        XCTAssertEqual(album.blobs.map(\.id), ["a", "b"])
        XCTAssertEqual(album.delivery, .queued)
    }
}
