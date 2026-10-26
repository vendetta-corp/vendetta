import Foundation

struct ShortcutKey: Equatable, Sendable {
  let name: String
  let keyCode: UInt32

  static func resolve(_ value: String) -> Self? {
    guard value.utf8.count <= 64 else {
      return nil
    }
    let normalized =
      value
      .trimmingCharacters(in: .whitespacesAndNewlines)
      .lowercased()
    let name = aliases[normalized] ?? normalized
    guard let keyCode = keyCodes[name] else {
      return nil
    }
    return Self(name: name, keyCode: keyCode)
  }

  private static let aliases: [String: String] = [
    "arrow_down": "down",
    "arrow_left": "left",
    "arrow_right": "right",
    "arrow_up": "up",
    "backslash": "\\",
    "backspace": "delete",
    "comma": ",",
    "enter": "return",
    "equal": "=",
    "equals": "=",
    "esc": "escape",
    "forwarddelete": "forward_delete",
    "grave": "`",
    "left_bracket": "[",
    "minus": "-",
    "pagedown": "page_down",
    "pageup": "page_up",
    "period": ".",
    "quote": "'",
    "right_bracket": "]",
    "semicolon": ";",
    "slash": "/",
  ]

  private static let keyCodes: [String: UInt32] = [
    "a": 0,
    "s": 1,
    "d": 2,
    "f": 3,
    "h": 4,
    "g": 5,
    "z": 6,
    "x": 7,
    "c": 8,
    "v": 9,
    "b": 11,
    "q": 12,
    "w": 13,
    "e": 14,
    "r": 15,
    "y": 16,
    "t": 17,
    "1": 18,
    "2": 19,
    "3": 20,
    "4": 21,
    "6": 22,
    "5": 23,
    "=": 24,
    "9": 25,
    "7": 26,
    "-": 27,
    "8": 28,
    "0": 29,
    "]": 30,
    "o": 31,
    "u": 32,
    "[": 33,
    "i": 34,
    "p": 35,
    "return": 36,
    "l": 37,
    "j": 38,
    "'": 39,
    "k": 40,
    ";": 41,
    "\\": 42,
    ",": 43,
    "/": 44,
    "n": 45,
    "m": 46,
    ".": 47,
    "tab": 48,
    "space": 49,
    "`": 50,
    "delete": 51,
    "escape": 53,
    "f17": 64,
    "f18": 79,
    "f19": 80,
    "f20": 90,
    "f5": 96,
    "f6": 97,
    "f7": 98,
    "f3": 99,
    "f8": 100,
    "f9": 101,
    "f11": 103,
    "f13": 105,
    "f16": 106,
    "f14": 107,
    "f10": 109,
    "f12": 111,
    "f15": 113,
    "help": 114,
    "home": 115,
    "page_up": 116,
    "forward_delete": 117,
    "f4": 118,
    "end": 119,
    "f2": 120,
    "page_down": 121,
    "f1": 122,
    "left": 123,
    "right": 124,
    "down": 125,
    "up": 126,
  ]
}
