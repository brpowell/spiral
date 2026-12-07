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
            ArtistInfo(key: key, name: name, trackIds: [], albumKeys: [], portrait: nil)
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

    func testTheFolderIsKeptOutOfBackups() throws {
        let folder = URL.temporaryDirectory.appending(path: "artwork-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        _ = ArtworkStore(transport: FakeArtworkHost(), folder: folder)
        XCTAssertEqual(try folder.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
    }

    @MainActor
    func testPrefetchSavesTheOfflineSizeOfWhatIsMissing() async throws {
        let folder = URL.temporaryDirectory.appending(path: "artwork-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let host = FakeArtworkHost()
        let store = ArtworkStore(transport: host, folder: folder)
        _ = await store.image(try XCTUnwrap(ArtworkKey(hash: "saved", size: .offline)))

        var reports: [ArtworkProgress] = []
        let complete = await store.prefetch(["saved", "a", "b", "c", "../bad", "a"], width: 2) { done, total in
            reports.append(ArtworkProgress(done: done, total: total))
        }

        XCTAssertTrue(complete)
        let requests = await host.requests
        XCTAssertEqual(Set(requests.dropFirst().map(\.0)), ["a", "b", "c"])
        XCTAssertEqual(Set(requests.map(\.1)), [ArtworkSize.offline.rawValue])
        XCTAssertEqual(reports.first, ArtworkProgress(done: 0, total: 3))
        XCTAssertEqual(reports.last, ArtworkProgress(done: 3, total: 3))
        for hash in ["a", "b", "c"] {
            XCTAssertTrue(store.isSaved(try XCTUnwrap(ArtworkKey(hash: hash, size: .offline))))
        }

        // Everything is on disk: a second run asks the host for nothing.
        let again = await store.prefetch(["saved", "a", "b", "c"])
        XCTAssertTrue(again)
        let after = await host.requests
        XCTAssertEqual(after.count, requests.count)
    }

    func testPrefetchStopsWhenTheHostGoesAwayAndResumesLater() async throws {
        let folder = URL.temporaryDirectory.appending(path: "artwork-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let host = FakeArtworkHost()
        await host.fail("b", with: .unreachable("offline"))
        let store = ArtworkStore(transport: host, folder: folder)
        let hashes = (0..<20).map { "h\($0)" } + ["b"]

        let first = await store.prefetch(["b"] + hashes, width: 1)
        XCTAssertFalse(first)
        let stopped = await host.requests.count
        XCTAssertLessThan(stopped, hashes.count, "it stops instead of trying every cover")

        await host.recover()
        let second = await store.prefetch(hashes, width: 3)
        XCTAssertTrue(second)
        let requested = await host.requests.dropFirst(stopped).map(\.0)
        XCTAssertEqual(requested.count, Set(requested).count)
        for hash in hashes {
            XCTAssertTrue(store.isSaved(try XCTUnwrap(ArtworkKey(hash: hash, size: .offline))), hash)
        }
    }

    func testACoverTheHostDoesNotHaveDoesNotBlockCompletion() async throws {
        let folder = URL.temporaryDirectory.appending(path: "artwork-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let host = FakeArtworkHost()
        await host.fail("gone", with: .status(404, "not found"))
        let complete = await ArtworkStore(transport: host, folder: folder).prefetch(["a", "gone"])
        XCTAssertTrue(complete)
    }

    func testAnotherSavedSizeStandsInWithoutAskingTheHost() async throws {
        let folder = URL.temporaryDirectory.appending(path: "artwork-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let host = FakeArtworkHost()
        let saved = await ArtworkStore(transport: host, folder: folder).prefetch(["abc"])
        XCTAssertTrue(saved)

        // A relaunch with the host offline.
        await host.fail("abc", with: .unreachable("offline"))
        let store = ArtworkStore(transport: host, folder: folder)
        let large = try XCTUnwrap(ArtworkKey(hash: "abc", size: .large))
        let before = await host.requests.count
        let stand = await store.nearest(large)
        XCTAssertNotNil(stand)
        let after = await host.requests.count
        XCTAssertEqual(after, before)
        let nothing = await store.nearest(try XCTUnwrap(ArtworkKey(hash: "other", size: .large)))
        XCTAssertNil(nothing)
    }
}

actor FakeArtworkHost: ArtworkTransport {
    private var failing: TransportError?
    private var failingHashes: [String: TransportError] = [:]
    private(set) var requests: [(String, Int)] = []

    init(failing: TransportError? = nil) {
        self.failing = failing
    }

    func fail(_ hash: String, with error: TransportError) {
        failingHashes[hash] = error
    }

    func recover() {
        failing = nil
        failingHashes = [:]
    }

    func artwork(hash: String, max: Int) async throws(TransportError) -> Data {
        requests.append((hash, max))
        if let failing = failingHashes[hash] ?? failing { throw failing }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4), format: format).pngData { context in
            UIColor.systemPink.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        }
    }
}
