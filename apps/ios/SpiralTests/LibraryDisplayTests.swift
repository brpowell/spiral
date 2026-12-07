import SpiralCore
import UIKit
import XCTest
@testable import Spiral

final class DisplayNameTests: XCTestCase {
    func testUnknownNamesAreTranslatedTextNotThePlaceholder() {
        XCTAssertEqual(DisplayName.album(nil), "Unknown Album")
        XCTAssertEqual(DisplayName.artist(nil), "Unknown Artist")
        XCTAssertNotEqual(DisplayName.album(nil), unknownKeyPart())
        XCTAssertEqual(DisplayName.album("Homogenic"), "Homogenic")
        XCTAssertEqual(DisplayName.artist("Björk"), "Björk")
    }

    func testTheReplicaGivesNilForUnknownAlbumsAndArtists() throws {
        let folder = URL.temporaryDirectory.appending(path: "replica-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let replica = try ReplicaFiles(folder: folder).open()
        _ = try replica.applySnapshotJson(json: snapshotFixture)

        // The fixture has a track with neither album nor artist.
        let unknownAlbum = try XCTUnwrap(try replica.albums().first { $0.title == nil })
        XCTAssertTrue(isUnknown(part: unknownAlbum.artistKey))
        XCTAssertEqual(DisplayName.album(unknownAlbum.title), "Unknown Album")
        XCTAssertNotNil(try replica.artists(mode: .discography).first { $0.name == nil })
    }
}

final class LibrarySortTests: XCTestCase {
    private func album(_ key: String, _ title: String?, _ artist: String? = "A") -> AlbumInfo {
        AlbumInfo(key: key, title: title, artist: artist, artistKey: artist ?? unknownKeyPart(),
                  year: nil, frontArtwork: nil, trackIds: [])
    }

    func testAlbumsSortByLocaleWithUnknownLast() {
        let albums = [album("1", "zebra"), album("2", nil), album("3", "Édith"), album("4", "apple"),
                      album("5", "Track 10"), album("6", "Track 2")]
        XCTAssertEqual(LibrarySort.albums(albums).map(\.key), ["4", "3", "6", "5", "1", "2"])
    }

    func testSameTitledAlbumsStayApartInAStableOrder() {
        let albums = [album("k2", "Greatest Hits", "B"), album("k1", "Greatest Hits", "B"),
                      album("k3", "Greatest Hits", "A")]
        XCTAssertEqual(LibrarySort.albums(albums).map(\.key), ["k3", "k1", "k2"])
    }

    func testArtistsSortByLocaleWithUnknownLast() {
        func artist(_ key: String, _ name: String?) -> ArtistInfo {
            ArtistInfo(key: key, name: name, trackIds: [], albumKeys: [])
        }
        let artists = [artist("1", nil), artist("2", "björk"), artist("3", "Air"), artist("4", "Ólafur")]
        XCTAssertEqual(LibrarySort.artists(artists).map(\.key), ["3", "2", "4", "1"])
    }

    func testAnArtistsAlbumsSortByTitleAndKeepTrackOrder() throws {
        let folder = URL.temporaryDirectory.appending(path: "replica-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let replica = try ReplicaFiles(folder: folder).open()
        _ = try replica.applySnapshotJson(json: snapshotFixture)
        let tracks = Dictionary(uniqueKeysWithValues: try replica.tracks().map { ($0.id, $0) })
        let albums = Dictionary(uniqueKeysWithValues: try replica.albums().map { ($0.key, $0) })
        let bjork = try XCTUnwrap(try replica.artists(mode: .discography).first { $0.name == "Björk" })

        let sections = LibrarySort.albumSections(trackIds: bjork.trackIds, tracksById: tracks, albumsByKey: albums)
        let homogenic = try XCTUnwrap(sections.first { $0.album?.title == "Homogenic" })
        // Disc 1 tracks 1 and 2, then disc 2: the order Rust gave.
        XCTAssertEqual(homogenic.tracks.map(\.id), ["t1", "t2", "t3"])
        let titles = sections.map { $0.album?.title }
        XCTAssertEqual(titles, titles.sorted { LibrarySort.compare($0, $1) == .orderedAscending })
    }
}

final class ArtworkTests: XCTestCase {
    func testKeysAreHashAndSize() throws {
        let hash = String(repeating: "ab", count: 32)
        let small = try XCTUnwrap(ArtworkKey(hash: hash, size: .small))
        let large = try XCTUnwrap(ArtworkKey(hash: hash, size: .large))
        XCTAssertEqual(small.fileName, "\(hash)-120")
        XCTAssertEqual(large.fileName, "\(hash)-600")
        XCTAssertNotEqual(small, large)
        XCTAssertEqual(ArtworkKey(hash: hash, size: .small), small)
    }

    func testOnlyPlainHashesMakeKeys() {
        for bad in ["", "../Library.db", "a/b", "a b", "%2e%2e", "ä", String(repeating: "a", count: 129)] {
            XCTAssertNil(ArtworkKey(hash: bad, size: .small), bad)
        }
    }

    func testTheSizeCoversTheCell() {
        XCTAssertEqual(ArtworkSize.covering(points: 40, scale: 3), .small)
        XCTAssertEqual(ArtworkSize.covering(points: 44, scale: 3), .medium)
        XCTAssertEqual(ArtworkSize.covering(points: 170, scale: 3), .large)
        XCTAssertEqual(ArtworkSize.covering(points: 400, scale: 3), .large)
    }

    func testImagesAreFetchedOnceThenReadFromDisk() async throws {
        let folder = URL.temporaryDirectory.appending(path: "artwork-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let host = FakeArtworkHost()
        let key = try XCTUnwrap(ArtworkKey(hash: "abc123", size: .medium))

        let first = ArtworkStore(transport: host, folder: folder)
        let fetched = await first.image(key)
        XCTAssertNotNil(fetched)
        XCTAssertTrue(FileManager.default.fileExists(atPath: first.file(for: key).path(percentEncoded: false)))
        XCTAssertNotNil(first.cached(key))

        // A new store (a relaunch) finds it on disk.
        let second = ArtworkStore(transport: host, folder: folder)
        XCTAssertNil(second.cached(key))
        let read = await second.image(key)
        XCTAssertNotNil(read)

        let requests = await host.requests
        XCTAssertEqual(requests.map(\.0), ["abc123"])
        XCTAssertEqual(requests.map(\.1), [300])
    }

    func testAMissingImageIsNil() async throws {
        let folder = URL.temporaryDirectory.appending(path: "artwork-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let host = FakeArtworkHost(failing: .status(404, "not found"))
        let key = try XCTUnwrap(ArtworkKey(hash: "missing", size: .small))
        let image = await ArtworkStore(transport: host, folder: folder).image(key)
        XCTAssertNil(image)
    }
}

actor FakeArtworkHost: ArtworkTransport {
    private let failing: TransportError?
    private(set) var requests: [(String, Int)] = []

    init(failing: TransportError? = nil) {
        self.failing = failing
    }

    func artwork(hash: String, max: Int) async throws(TransportError) -> Data {
        requests.append((hash, max))
        if let failing { throw failing }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4), format: format).pngData { context in
            UIColor.systemPink.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        }
    }
}
