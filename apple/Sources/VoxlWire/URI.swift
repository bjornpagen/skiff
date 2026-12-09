/// RFC 3986 (+ RFC 6874 IPv6 zone identifier) URI parser matching `protovalidate` `string.uri`.
///
/// Returns `nil` if `s` is not a valid RFC 3986 URI.
/// Returns `.some(nil)` if valid with no authority component.
/// Returns `.some(.some(host))` if valid with an authority component (where `host` may be empty).
internal func parseRFC3986URI(_ s: String) -> String?? {
    let bytes = Array(s.utf8)
    for byte in bytes where byte >= 0x80 {
        return nil
    }
    var parser = URIParser(bytes: bytes)
    guard parser.parseURI() else {
        return nil
    }
    guard let range = parser.hostRange else {
        return .some(nil)
    }
    return .some(String(decoding: bytes[range], as: UTF8.self))
}

private struct URIParser {
    let bytes: [UInt8]
    var index: Int = 0
    var pctEncodedFound: Bool = false
    var hostRange: Range<Int>? = nil

    private func peek() -> UInt8? {
        index < bytes.count ? bytes[index] : nil
    }

    private mutating func take(_ byte: UInt8) -> Bool {
        if peek() == byte {
            index += 1
            return true
        }
        return false
    }

    private mutating func alpha() -> Bool {
        if let c = peek(), isASCIIAlpha(c) {
            index += 1
            return true
        }
        return false
    }

    private mutating func digit() -> Bool {
        if let c = peek(), isASCIIDigit(c) {
            index += 1
            return true
        }
        return false
    }

    private mutating func hexdig() -> Bool {
        if let c = peek(), isASCIIHexDigit(c) {
            index += 1
            return true
        }
        return false
    }

    private mutating func unreserved() -> Bool {
        guard let c = peek() else { return false }
        if isASCIIAlpha(c) || isASCIIDigit(c)
            || c == 0x2D || c == 0x2E || c == 0x5F || c == 0x7E
        {
            index += 1
            return true
        }
        return false
    }

    private mutating func subDelims() -> Bool {
        guard let c = peek() else { return false }
        switch c {
        case 0x21, 0x24, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x3B, 0x3D:
            index += 1
            return true
        default:
            return false
        }
    }

    private mutating func pctEncoded() -> Bool {
        let start = index
        if take(0x25) && hexdig() && hexdig() {
            pctEncodedFound = true
            return true
        }
        index = start
        return false
    }

    private mutating func pchar() -> Bool {
        unreserved() || pctEncoded() || subDelims() || take(0x3A) || take(0x40)
    }

    mutating func parseURI() -> Bool {
        let start = index
        guard scheme() && take(0x3A) && hierPart() else {
            index = start
            return false
        }
        if take(0x3F) && !query() {
            return false
        }
        if take(0x23) && !fragment() {
            return false
        }
        return index == bytes.count
    }

    private mutating func scheme() -> Bool {
        let start = index
        if alpha() {
            while alpha() || digit() || take(0x2B) || take(0x2D) || take(0x2E) {}
            if peek() == 0x3A {
                return true
            }
        }
        index = start
        return false
    }

    private mutating func hierPart() -> Bool {
        let start = index
        if take(0x2F) && take(0x2F) && authority() && pathAbempty() {
            return true
        }
        index = start
        hostRange = nil
        return pathAbsolute() || pathRootless() || pathEmpty()
    }

    private func isAuthorityEnd() -> Bool {
        switch peek() {
        case nil, 0x2F, 0x3F, 0x23:
            return true
        default:
            return false
        }
    }

    private mutating func authority() -> Bool {
        let start = index
        if userinfo() && !take(0x40) {
            index = start
            return false
        }
        if !host() {
            index = start
            return false
        }
        if take(0x3A) && !port() {
            index = start
            hostRange = nil
            return false
        }
        if !isAuthorityEnd() {
            index = start
            hostRange = nil
            return false
        }
        return true
    }

    private mutating func userinfo() -> Bool {
        let start = index
        while true {
            if unreserved() || pctEncoded() || subDelims() || take(0x3A) {
                continue
            }
            if peek() == 0x40 {
                return true
            }
            index = start
            return false
        }
    }

    private mutating func host() -> Bool {
        let start = index
        pctEncodedFound = false
        let ok = peek() == 0x5B ? ipLiteral() : regName()
        guard ok else { return false }
        if pctEncodedFound && !isValidPctUTF8(bytes[start..<index]) {
            index = start
            return false
        }
        hostRange = start..<index
        return true
    }

    private mutating func port() -> Bool {
        let start = index
        while digit() {}
        if isAuthorityEnd() {
            return true
        }
        index = start
        return false
    }

    private mutating func ipLiteral() -> Bool {
        let start = index
        if take(0x5B) {
            let j = index
            if ipv6Address() && take(0x5D) {
                return true
            }
            index = j
            if ipv6AddrZ() && take(0x5D) {
                return true
            }
            index = j
            if ipvFuture() && take(0x5D) {
                return true
            }
        }
        index = start
        return false
    }

    private mutating func ipv6Address() -> Bool {
        let start = index
        while hexdig() || take(0x3A) || take(0x2E) {}
        if isValidIPv6Address(bytes[start..<index]) {
            return true
        }
        index = start
        return false
    }

    private mutating func ipv6AddrZ() -> Bool {
        let start = index
        if ipv6Address() && take(0x25) && take(0x32) && take(0x35) && zoneID() {
            return true
        }
        index = start
        return false
    }

    private mutating func zoneID() -> Bool {
        let start = index
        while unreserved() || pctEncoded() {}
        if index > start {
            return true
        }
        index = start
        return false
    }

    private mutating func ipvFuture() -> Bool {
        let start = index
        if take(0x76) && hexdig() {
            while hexdig() {}
            if take(0x2E) {
                var count = 0
                while unreserved() || subDelims() || take(0x3A) {
                    count += 1
                }
                if count >= 1 {
                    return true
                }
            }
        }
        index = start
        return false
    }

    private mutating func regName() -> Bool {
        let start = index
        while true {
            if unreserved() || pctEncoded() || subDelims() {
                continue
            }
            if peek() == 0x3A || isAuthorityEnd() {
                return true
            }
            index = start
            return false
        }
    }

    private func isPathEnd() -> Bool {
        switch peek() {
        case nil, 0x3F, 0x23:
            return true
        default:
            return false
        }
    }

    private mutating func pathAbempty() -> Bool {
        let start = index
        while take(0x2F) {
            segment()
        }
        if isPathEnd() {
            return true
        }
        index = start
        return false
    }

    private mutating func pathAbsolute() -> Bool {
        let start = index
        if take(0x2F) {
            if segmentNZ() {
                while take(0x2F) {
                    segment()
                }
            }
            if isPathEnd() {
                return true
            }
        }
        index = start
        return false
    }

    private mutating func pathRootless() -> Bool {
        let start = index
        if segmentNZ() {
            while take(0x2F) {
                segment()
            }
            if isPathEnd() {
                return true
            }
        }
        index = start
        return false
    }

    private func pathEmpty() -> Bool {
        isPathEnd()
    }

    private mutating func segment() {
        while pchar() {}
    }

    private mutating func segmentNZ() -> Bool {
        let start = index
        if pchar() {
            while pchar() {}
            return true
        }
        index = start
        return false
    }

    private mutating func query() -> Bool {
        let start = index
        while true {
            if pchar() || take(0x2F) || take(0x3F) {
                continue
            }
            if peek() == nil || peek() == 0x23 {
                return true
            }
            index = start
            return false
        }
    }

    private mutating func fragment() -> Bool {
        let start = index
        while true {
            if pchar() || take(0x2F) || take(0x3F) {
                continue
            }
            if index == bytes.count {
                return true
            }
            index = start
            return false
        }
    }
}

private func isASCIIAlpha(_ b: UInt8) -> Bool {
    (0x41...0x5A).contains(b) || (0x61...0x7A).contains(b)
}

private func isASCIIDigit(_ b: UInt8) -> Bool {
    (0x30...0x39).contains(b)
}

private func isASCIIHexDigit(_ b: UInt8) -> Bool {
    isASCIIDigit(b) || (0x41...0x46).contains(b) || (0x61...0x66).contains(b)
}

private func hexValue(_ b: UInt8) -> UInt8? {
    switch b {
    case 0x30...0x39: return b - 0x30
    case 0x41...0x46: return b - 0x41 + 10
    case 0x61...0x66: return b - 0x61 + 10
    default: return nil
    }
}

private func isValidPctUTF8(_ raw: ArraySlice<UInt8>) -> Bool {
    var out = [UInt8]()
    out.reserveCapacity(raw.count)
    var i = raw.startIndex
    while i < raw.endIndex {
        if raw[i] == 0x25 {
            guard i + 2 < raw.endIndex,
                  let hi = hexValue(raw[i + 1]),
                  let lo = hexValue(raw[i + 2])
            else {
                return false
            }
            out.append((hi << 4) | lo)
            i += 3
        } else {
            out.append(raw[i])
            i += 1
        }
    }
    return String(validating: out, as: UTF8.self) != nil
}

private func isValidH16(_ part: ArraySlice<UInt8>) -> Bool {
    guard (1...4).contains(part.count) else { return false }
    return part.allSatisfy(isASCIIHexDigit)
}

private func isValidDecOctet(_ part: ArraySlice<UInt8>) -> Bool {
    switch part.count {
    case 1:
        return isASCIIDigit(part[part.startIndex])
    case 2:
        let a = part[part.startIndex]
        let b = part[part.startIndex + 1]
        return (0x31...0x39).contains(a) && isASCIIDigit(b)
    case 3:
        let a = part[part.startIndex]
        let b = part[part.startIndex + 1]
        let c = part[part.startIndex + 2]
        if a == 0x31 {
            return isASCIIDigit(b) && isASCIIDigit(c)
        }
        if a == 0x32 {
            if (0x30...0x34).contains(b) {
                return isASCIIDigit(c)
            }
            if b == 0x35 {
                return (0x30...0x35).contains(c)
            }
        }
        return false
    default:
        return false
    }
}

private func isValidIPv4Address(_ part: ArraySlice<UInt8>) -> Bool {
    let octets = part.split(separator: 0x2E, omittingEmptySubsequences: false)
    guard octets.count == 4 else { return false }
    return octets.allSatisfy(isValidDecOctet)
}

private func isValidIPv6Address(_ slice: ArraySlice<UInt8>) -> Bool {
    guard !slice.isEmpty else { return false }

    // Find at most one "::".
    var doubleColon: Int? = nil
    var i = slice.startIndex
    while i + 1 < slice.endIndex {
        if slice[i] == 0x3A && slice[i + 1] == 0x3A {
            if doubleColon != nil {
                return false
            }
            doubleColon = i
            i += 2
        } else {
            i += 1
        }
    }

    func countGroups(_ segment: ArraySlice<UInt8>, allowIPv4Tail: Bool) -> Int? {
        if segment.isEmpty { return 0 }
        let parts = segment.split(separator: 0x3A, omittingEmptySubsequences: false)
        var groups = 0
        for (idx, part) in parts.enumerated() {
            if allowIPv4Tail && idx == parts.count - 1 && part.contains(0x2E) {
                guard isValidIPv4Address(part) else { return nil }
                groups += 2
            } else {
                guard isValidH16(part) else { return nil }
                groups += 1
            }
        }
        return groups
    }

    if let dc = doubleColon {
        let left = slice[slice.startIndex..<dc]
        let right = slice[(dc + 2)..<slice.endIndex]
        guard let leftCount = countGroups(left, allowIPv4Tail: false),
              let rightCount = countGroups(right, allowIPv4Tail: true)
        else {
            return false
        }
        return leftCount + rightCount <= 7
    } else {
        return countGroups(slice, allowIPv4Tail: true) == 8
    }
}
