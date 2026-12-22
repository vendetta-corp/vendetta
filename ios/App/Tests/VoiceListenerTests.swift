import Foundation
import VendettaKit
import XCTest

@testable import Vendetta

/// When voice mode takes the owner's turn, from the recognizer's words.
final class VoiceTurnTakingTests: XCTestCase {
    /// Noise brings the recognizer no words, only nothing or stray marks:
    /// no turn starts, however long it goes on.
    func testNoiseNeverStartsATurn() {
        var turn = WordTurn()
        for (index, text) in ["", " ", "…", "-", ".", ""].enumerated() {
            XCTAssertFalse(turn.words(text, at: Double(index)))
        }
        XCTAssertFalse(turn.heard)
        XCTAssertFalse(turn.ended(at: 30))
    }

    /// The turn starts at the first word, goes on while the words change,
    /// revisions included, and ends 0.8 s after they last did.
    func testATurnEndsSoonAfterTheLastWord() {
        var turn = WordTurn()
        XCTAssertTrue(turn.words("Check", at: 3.0))
        XCTAssertFalse(turn.words("Check the", at: 3.4))
        // The same words again are no new speech.
        XCTAssertFalse(turn.words("Check the", at: 3.6))
        XCTAssertFalse(turn.ended(at: 4.1))
        // A pause shorter than the end keeps the turn.
        XCTAssertFalse(turn.words("Check the build", at: 4.15))
        // The recognizer revises a word: still speech.
        XCTAssertFalse(turn.words("Check the builds", at: 4.5))
        XCTAssertFalse(turn.ended(at: 5.2))
        XCTAssertTrue(turn.ended(at: 5.31))
        XCTAssertEqual(turn.firstWord, 3.0)
        XCTAssertEqual(turn.lastWord, 4.5)
        // Its end is said once; words that come after go on with it, and it ends again.
        XCTAssertFalse(turn.ended(at: 6))
        XCTAssertTrue(turn.words("Check the builds and the tests", at: 6.5))
        XCTAssertFalse(turn.words("Check the builds and the tests too", at: 6.8))
        XCTAssertEqual(turn.firstWord, 3.0)
        XCTAssertFalse(turn.ended(at: 7.5))
        XCTAssertTrue(turn.ended(at: 7.61))
    }

    /// The note starts a little before the first word, as the recognizer
    /// reports it late, and never before the turn's audio.
    func testTheNoteLeavesOutWhatCameBeforeTheWords() {
        var turn = WordTurn()
        _ = turn.words("Hello", at: 12)
        XCTAssertEqual(turn.start, 12 - WordTurn.lead)
        var early = WordTurn()
        _ = early.words("Hi", at: 0.4)
        XCTAssertEqual(early.start, 0)
    }

    /// The level detector, where nothing recognizes speech: a steady room
    /// starts nothing; speech above it starts a turn and a pause ends it.
    func testTheLevelDetectorHearsSpeechAboveTheRoom() {
        let gate = LevelGate()
        var time: TimeInterval = 0
        func feed(_ level: Float, for seconds: TimeInterval) -> [LevelGateEvent?] {
            var events: [LevelGateEvent?] = []
            let end = time + seconds
            while time < end {
                events.append(gate.feed(level: level, time: time))
                time += 0.1
            }
            return events
        }
        XCTAssertFalse(feed(0.35, for: 5).contains(.heard), "a steady room is the floor")
        XCTAssertEqual(feed(0.7, for: 1).filter { $0 == .heard }.count, 1)
        XCTAssertFalse(feed(0.4, for: 1).contains(.ended), "a short pause keeps the turn")
        XCTAssertFalse(feed(0.7, for: 0.5).contains(.ended))
        XCTAssertTrue(feed(0.36, for: 2).contains(.ended))
    }

    func testTheOrbLevelIsDecibelsFromMinusFifty() {
        XCTAssertEqual(micLevel(rms: 0), 0)
        XCTAssertEqual(micLevel(rms: 1), 1, accuracy: 0.0001)
        XCTAssertEqual(micLevel(rms: 0.1), 0.6, accuracy: 0.0001)
        XCTAssertEqual(micLevel(rms: 0.001), 0, accuracy: 0.0001)
    }
}
