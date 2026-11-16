import Foundation

#if canImport(Darwin)
  import Darwin
#elseif canImport(Glibc)
  import Glibc
#endif

public func readPipeChunk(
  from handle: FileHandle,
  maximumBytes: Int
) throws -> Data {
  precondition(maximumBytes > 0)
  var buffer = [UInt8](repeating: 0, count: maximumBytes)
  let count = try buffer.withUnsafeMutableBytes { bytes -> Int in
    while true {
      #if canImport(Darwin)
        let count = Darwin.read(
          handle.fileDescriptor,
          bytes.baseAddress,
          bytes.count
        )
      #else
        let count = Glibc.read(
          handle.fileDescriptor,
          bytes.baseAddress,
          bytes.count
        )
      #endif
      if count >= 0 {
        return count
      }
      if errno != EINTR {
        throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
      }
    }
  }
  return Data(buffer.prefix(count))
}
