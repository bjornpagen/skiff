import Foundation
import SkiffWire

/// Reads complete varint-framed messages from a `ByteStream`, preferring the stream's
/// zero-allocation `FramedByteStream` fast path when available.
final class MessageReader: @unchecked Sendable {
    private let stream: any ByteStream
    private var framer = Framer()

    init(stream: any ByteStream) {
        self.stream = stream
    }

    func next() async -> FramedArrived {
        if let framed = stream as? any FramedByteStream {
            return await framed.readMessage()
        }
        while true {
            do throws(ProtocolError) {
                if let message = try framer.nextFrame() {
                    return .message(message)
                }
            } catch {
                return .malformed(error)
            }
            switch await stream.read() {
            case .data(let chunk):
                framer.push(chunk)
            case .ended(let how):
                do throws(ProtocolError) {
                    try framer.finish()
                    return .ended(how)
                } catch {
                    return .malformed(error)
                }
            }
        }
    }
}
