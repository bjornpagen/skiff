/// Physical USB HID Keyboard/Keypad usages (usage page 0x07), matching `UIKey.keyCode`
/// directly, W3C `KeyboardEvent.code`, Linux `evdev`, and macOS Quartz virtual key codes.
///
/// Exactly the 144 usages in `0x04...0xE7` from Chromium's
/// `ui/events/keycodes/dom/dom_code_data.inc` (commit 863ae6f44a6d93d0aaa3674b0554f4a9298d5fd1).
public enum KeyUsage: UInt32, CaseIterable, Hashable, Sendable, Comparable {
    case keyA = 0x04
    case keyB = 0x05
    case keyC = 0x06
    case keyD = 0x07
    case keyE = 0x08
    case keyF = 0x09
    case keyG = 0x0A
    case keyH = 0x0B
    case keyI = 0x0C
    case keyJ = 0x0D
    case keyK = 0x0E
    case keyL = 0x0F
    case keyM = 0x10
    case keyN = 0x11
    case keyO = 0x12
    case keyP = 0x13
    case keyQ = 0x14
    case keyR = 0x15
    case keyS = 0x16
    case keyT = 0x17
    case keyU = 0x18
    case keyV = 0x19
    case keyW = 0x1A
    case keyX = 0x1B
    case keyY = 0x1C
    case keyZ = 0x1D
    case digit1 = 0x1E
    case digit2 = 0x1F
    case digit3 = 0x20
    case digit4 = 0x21
    case digit5 = 0x22
    case digit6 = 0x23
    case digit7 = 0x24
    case digit8 = 0x25
    case digit9 = 0x26
    case digit0 = 0x27
    case enter = 0x28
    case escape = 0x29
    case backspace = 0x2A
    case tab = 0x2B
    case space = 0x2C
    case minus = 0x2D
    case equal = 0x2E
    case bracketLeft = 0x2F
    case bracketRight = 0x30
    case backslash = 0x31
    case semicolon = 0x33
    case quote = 0x34
    case backquote = 0x35
    case comma = 0x36
    case period = 0x37
    case slash = 0x38
    case capsLock = 0x39
    case f1 = 0x3A
    case f2 = 0x3B
    case f3 = 0x3C
    case f4 = 0x3D
    case f5 = 0x3E
    case f6 = 0x3F
    case f7 = 0x40
    case f8 = 0x41
    case f9 = 0x42
    case f10 = 0x43
    case f11 = 0x44
    case f12 = 0x45
    case printScreen = 0x46
    case scrollLock = 0x47
    case pause = 0x48
    case insert = 0x49
    case home = 0x4A
    case pageUp = 0x4B
    case delete = 0x4C
    case end = 0x4D
    case pageDown = 0x4E
    case arrowRight = 0x4F
    case arrowLeft = 0x50
    case arrowDown = 0x51
    case arrowUp = 0x52
    case numLock = 0x53
    case numpadDivide = 0x54
    case numpadMultiply = 0x55
    case numpadSubtract = 0x56
    case numpadAdd = 0x57
    case numpadEnter = 0x58
    case numpad1 = 0x59
    case numpad2 = 0x5A
    case numpad3 = 0x5B
    case numpad4 = 0x5C
    case numpad5 = 0x5D
    case numpad6 = 0x5E
    case numpad7 = 0x5F
    case numpad8 = 0x60
    case numpad9 = 0x61
    case numpad0 = 0x62
    case numpadDecimal = 0x63
    case intlBackslash = 0x64
    case contextMenu = 0x65
    case power = 0x66
    case numpadEqual = 0x67
    case f13 = 0x68
    case f14 = 0x69
    case f15 = 0x6A
    case f16 = 0x6B
    case f17 = 0x6C
    case f18 = 0x6D
    case f19 = 0x6E
    case f20 = 0x6F
    case f21 = 0x70
    case f22 = 0x71
    case f23 = 0x72
    case f24 = 0x73
    case `open` = 0x74
    case help = 0x75
    case select = 0x77
    case again = 0x79
    case undo = 0x7A
    case cut = 0x7B
    case copy = 0x7C
    case paste = 0x7D
    case find = 0x7E
    case audioVolumeMute = 0x7F
    case audioVolumeUp = 0x80
    case audioVolumeDown = 0x81
    case numpadComma = 0x85
    case intlRo = 0x87
    case kanaMode = 0x88
    case intlYen = 0x89
    case convert = 0x8A
    case nonConvert = 0x8B
    case lang1 = 0x90
    case lang2 = 0x91
    case lang3 = 0x92
    case lang4 = 0x93
    case lang5 = 0x94
    case numpadParenLeft = 0xB6
    case numpadParenRight = 0xB7
    case controlLeft = 0xE0
    case shiftLeft = 0xE1
    case altLeft = 0xE2
    case metaLeft = 0xE3
    case controlRight = 0xE4
    case shiftRight = 0xE5
    case altRight = 0xE6
    case metaRight = 0xE7

    public static func < (lhs: KeyUsage, rhs: KeyUsage) -> Bool {
        lhs.rawValue < rhs.rawValue
    }

    /// The USB HID usage page 0x07 code (`0x04...0xE7`).
    public var hid: UInt32 { rawValue }

    /// The Linux `evdev` keycode (`1...194`).
    public var evdev: UInt16 { metadata.evdev }

    /// The macOS Quartz virtual key code (`kVK_*`), or `nil` when macOS has none.
    /// Note that `0x00` is `kVK_ANSI_A` (`KeyUsage.keyA`).
    public var macVirtualKey: UInt16? { metadata.macVirtualKey }

    /// The W3C `KeyboardEvent.code` string.
    public var domCode: String { metadata.domCode }

    /// Looks up a key by its USB HID usage page 0x07 code in O(1) time.
    public static func fromHID(_ hid: UInt32) -> KeyUsage? {
        guard hid < UInt32(hidTable.count) else { return nil }
        return hidTable[Int(hid)]
    }

    /// Looks up a key by its Linux `evdev` keycode in O(1) time.
    public static func fromEvdev(_ evdev: UInt16) -> KeyUsage? {
        guard Int(evdev) < evdevTable.count else { return nil }
        return evdevTable[Int(evdev)]
    }

    /// Looks up a key by its macOS Quartz virtual key code (`kVK_*`) in O(1) time.
    public static func fromMacVirtualKey(_ vk: UInt16) -> KeyUsage? {
        guard Int(vk) < macVirtualKeyTable.count else { return nil }
        return macVirtualKeyTable[Int(vk)]
    }

    /// Looks up a key by its W3C `KeyboardEvent.code` string in O(1) time.
    public static func fromDOMCode(_ code: String) -> KeyUsage? {
        domCodeTable[code]
    }

    private static let hidTable: [KeyUsage?] = {
        var table = [KeyUsage?](repeating: nil, count: 256)
        for key in KeyUsage.allCases {
            table[Int(key.hid)] = key
        }
        return table
    }()

    private static let evdevTable: [KeyUsage?] = {
        var table = [KeyUsage?](repeating: nil, count: 256)
        for key in KeyUsage.allCases {
            table[Int(key.evdev)] = key
        }
        return table
    }()

    private static let macVirtualKeyTable: [KeyUsage?] = {
        var table = [KeyUsage?](repeating: nil, count: 128)
        for key in KeyUsage.allCases {
            if let vk = key.macVirtualKey {
                table[Int(vk)] = key
            }
        }
        return table
    }()

    private static let domCodeTable: [String: KeyUsage] = {
        var table = [String: KeyUsage](minimumCapacity: KeyUsage.allCases.count)
        for key in KeyUsage.allCases {
            table[key.domCode] = key
        }
        return table
    }()

    private var metadata: (evdev: UInt16, macVirtualKey: UInt16?, domCode: String) {
        switch self {
        case .keyA: return (30, 0x00, "KeyA")
        case .keyB: return (48, 0x0B, "KeyB")
        case .keyC: return (46, 0x08, "KeyC")
        case .keyD: return (32, 0x02, "KeyD")
        case .keyE: return (18, 0x0E, "KeyE")
        case .keyF: return (33, 0x03, "KeyF")
        case .keyG: return (34, 0x05, "KeyG")
        case .keyH: return (35, 0x04, "KeyH")
        case .keyI: return (23, 0x22, "KeyI")
        case .keyJ: return (36, 0x26, "KeyJ")
        case .keyK: return (37, 0x28, "KeyK")
        case .keyL: return (38, 0x25, "KeyL")
        case .keyM: return (50, 0x2E, "KeyM")
        case .keyN: return (49, 0x2D, "KeyN")
        case .keyO: return (24, 0x1F, "KeyO")
        case .keyP: return (25, 0x23, "KeyP")
        case .keyQ: return (16, 0x0C, "KeyQ")
        case .keyR: return (19, 0x0F, "KeyR")
        case .keyS: return (31, 0x01, "KeyS")
        case .keyT: return (20, 0x11, "KeyT")
        case .keyU: return (22, 0x20, "KeyU")
        case .keyV: return (47, 0x09, "KeyV")
        case .keyW: return (17, 0x0D, "KeyW")
        case .keyX: return (45, 0x07, "KeyX")
        case .keyY: return (21, 0x10, "KeyY")
        case .keyZ: return (44, 0x06, "KeyZ")
        case .digit1: return (2, 0x12, "Digit1")
        case .digit2: return (3, 0x13, "Digit2")
        case .digit3: return (4, 0x14, "Digit3")
        case .digit4: return (5, 0x15, "Digit4")
        case .digit5: return (6, 0x17, "Digit5")
        case .digit6: return (7, 0x16, "Digit6")
        case .digit7: return (8, 0x1A, "Digit7")
        case .digit8: return (9, 0x1C, "Digit8")
        case .digit9: return (10, 0x19, "Digit9")
        case .digit0: return (11, 0x1D, "Digit0")
        case .enter: return (28, 0x24, "Enter")
        case .escape: return (1, 0x35, "Escape")
        case .backspace: return (14, 0x33, "Backspace")
        case .tab: return (15, 0x30, "Tab")
        case .space: return (57, 0x31, "Space")
        case .minus: return (12, 0x1B, "Minus")
        case .equal: return (13, 0x18, "Equal")
        case .bracketLeft: return (26, 0x21, "BracketLeft")
        case .bracketRight: return (27, 0x1E, "BracketRight")
        case .backslash: return (43, 0x2A, "Backslash")
        case .semicolon: return (39, 0x29, "Semicolon")
        case .quote: return (40, 0x27, "Quote")
        case .backquote: return (41, 0x32, "Backquote")
        case .comma: return (51, 0x2B, "Comma")
        case .period: return (52, 0x2F, "Period")
        case .slash: return (53, 0x2C, "Slash")
        case .capsLock: return (58, 0x39, "CapsLock")
        case .f1: return (59, 0x7A, "F1")
        case .f2: return (60, 0x78, "F2")
        case .f3: return (61, 0x63, "F3")
        case .f4: return (62, 0x76, "F4")
        case .f5: return (63, 0x60, "F5")
        case .f6: return (64, 0x61, "F6")
        case .f7: return (65, 0x62, "F7")
        case .f8: return (66, 0x64, "F8")
        case .f9: return (67, 0x65, "F9")
        case .f10: return (68, 0x6D, "F10")
        case .f11: return (87, 0x67, "F11")
        case .f12: return (88, 0x6F, "F12")
        case .printScreen: return (99, nil, "PrintScreen")
        case .scrollLock: return (70, nil, "ScrollLock")
        case .pause: return (119, nil, "Pause")
        case .insert: return (110, 0x72, "Insert")
        case .home: return (102, 0x73, "Home")
        case .pageUp: return (104, 0x74, "PageUp")
        case .delete: return (111, 0x75, "Delete")
        case .end: return (107, 0x77, "End")
        case .pageDown: return (109, 0x79, "PageDown")
        case .arrowRight: return (106, 0x7C, "ArrowRight")
        case .arrowLeft: return (105, 0x7B, "ArrowLeft")
        case .arrowDown: return (108, 0x7D, "ArrowDown")
        case .arrowUp: return (103, 0x7E, "ArrowUp")
        case .numLock: return (69, 0x47, "NumLock")
        case .numpadDivide: return (98, 0x4B, "NumpadDivide")
        case .numpadMultiply: return (55, 0x43, "NumpadMultiply")
        case .numpadSubtract: return (74, 0x4E, "NumpadSubtract")
        case .numpadAdd: return (78, 0x45, "NumpadAdd")
        case .numpadEnter: return (96, 0x4C, "NumpadEnter")
        case .numpad1: return (79, 0x53, "Numpad1")
        case .numpad2: return (80, 0x54, "Numpad2")
        case .numpad3: return (81, 0x55, "Numpad3")
        case .numpad4: return (75, 0x56, "Numpad4")
        case .numpad5: return (76, 0x57, "Numpad5")
        case .numpad6: return (77, 0x58, "Numpad6")
        case .numpad7: return (71, 0x59, "Numpad7")
        case .numpad8: return (72, 0x5B, "Numpad8")
        case .numpad9: return (73, 0x5C, "Numpad9")
        case .numpad0: return (82, 0x52, "Numpad0")
        case .numpadDecimal: return (83, 0x41, "NumpadDecimal")
        case .intlBackslash: return (86, 0x0A, "IntlBackslash")
        case .contextMenu: return (127, 0x6E, "ContextMenu")
        case .power: return (116, nil, "Power")
        case .numpadEqual: return (117, 0x51, "NumpadEqual")
        case .f13: return (183, 0x69, "F13")
        case .f14: return (184, 0x6B, "F14")
        case .f15: return (185, 0x71, "F15")
        case .f16: return (186, 0x6A, "F16")
        case .f17: return (187, 0x40, "F17")
        case .f18: return (188, 0x4F, "F18")
        case .f19: return (189, 0x50, "F19")
        case .f20: return (190, 0x5A, "F20")
        case .f21: return (191, nil, "F21")
        case .f22: return (192, nil, "F22")
        case .f23: return (193, nil, "F23")
        case .f24: return (194, nil, "F24")
        case .open: return (134, nil, "Open")
        case .help: return (138, nil, "Help")
        case .select: return (132, nil, "Select")
        case .again: return (129, nil, "Again")
        case .undo: return (131, nil, "Undo")
        case .cut: return (137, nil, "Cut")
        case .copy: return (133, nil, "Copy")
        case .paste: return (135, nil, "Paste")
        case .find: return (136, nil, "Find")
        case .audioVolumeMute: return (113, 0x4A, "AudioVolumeMute")
        case .audioVolumeUp: return (115, 0x48, "AudioVolumeUp")
        case .audioVolumeDown: return (114, 0x49, "AudioVolumeDown")
        case .numpadComma: return (121, 0x5F, "NumpadComma")
        case .intlRo: return (89, 0x5E, "IntlRo")
        case .kanaMode: return (93, nil, "KanaMode")
        case .intlYen: return (124, 0x5D, "IntlYen")
        case .convert: return (92, nil, "Convert")
        case .nonConvert: return (94, nil, "NonConvert")
        case .lang1: return (122, 0x68, "Lang1")
        case .lang2: return (123, 0x66, "Lang2")
        case .lang3: return (90, nil, "Lang3")
        case .lang4: return (91, nil, "Lang4")
        case .lang5: return (85, nil, "Lang5")
        case .numpadParenLeft: return (179, nil, "NumpadParenLeft")
        case .numpadParenRight: return (180, nil, "NumpadParenRight")
        case .controlLeft: return (29, 0x3B, "ControlLeft")
        case .shiftLeft: return (42, 0x38, "ShiftLeft")
        case .altLeft: return (56, 0x3A, "AltLeft")
        case .metaLeft: return (125, 0x37, "MetaLeft")
        case .controlRight: return (97, 0x3E, "ControlRight")
        case .shiftRight: return (54, 0x3C, "ShiftRight")
        case .altRight: return (100, 0x3D, "AltRight")
        case .metaRight: return (126, 0x36, "MetaRight")
        }
    }
}
