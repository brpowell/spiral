import Foundation

/// Why playback stopped, as the player shows it.
enum PlaybackFailure: Error, Equatable {
    /// The host stopped answering, or never did.
    case unreachable
    /// Something answered with a key other than the pinned one.
    case otherKey
    /// The host no longer accepts this device.
    case unauthorized
    /// The host is serving too many streams.
    case busy
    /// The host has no file for the track.
    case notFound
    /// The file arrived but this phone can't play it.
    case unplayable
    /// The host answered with something else.
    case host(Int)

    init(_ failure: StreamFailure) {
        switch failure {
        case .unreachable: self = .unreachable
        case .otherKey: self = .otherKey
        case .unauthorized: self = .unauthorized
        case .busy: self = .busy
        case .notFound: self = .notFound
        case .badResponse(let status): self = .host(status)
        }
    }

    /// From a request made before streaming starts. Nil for a cancel.
    init?(_ error: TransportError) {
        switch error {
        case .unreachable: self = .unreachable
        case .unauthorized: self = .unauthorized
        case .busy: self = .busy
        case .status(let status, _): self = .host(status)
        case .cancelled: return nil
        }
    }

    func message(host: String) -> String {
        switch self {
        case .unreachable:
            String(localized: "Lost the connection to \(host). Check that both are on the same network, then try again.")
        case .otherKey:
            String(localized: "Something answered with a different key than \(host)'s, so playback stopped.")
        case .unauthorized:
            String(localized: "\(host) no longer accepts this phone.")
        case .busy:
            String(localized: "\(host) is busy. Try again in a moment.")
        case .notFound:
            String(localized: "\(host) doesn't have the file for this song.")
        case .unplayable:
            String(localized: "This song couldn't be played on this phone.")
        case .host(let status):
            String(localized: "\(host) answered with an error (\(status)).")
        }
    }
}
