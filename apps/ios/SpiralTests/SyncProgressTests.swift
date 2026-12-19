import XCTest
@testable import Spiral

final class SyncProgressTests: XCTestCase {
    private typealias Work = SyncProgress.Work

    func testNothingUnderWayIsNoPercentage() {
        var progress = SyncProgress()
        XCTAssertNil(progress.update(Work()))
        XCTAssertEqual(progress.update(Work(catalog: 0)), 0)
        XCTAssertNil(progress.update(Work()))
    }

    func testEverythingCountsTogether() {
        var progress = SyncProgress()
        // 2 MB of catalog, 10 covers of 100 kB and 7 MB of downloads.
        let downloads = DownloadBatch.Progress(done: 0, total: 7_000_000)
        XCTAssertEqual(progress.update(Work(catalog: 0.5, covers: .init(done: 0, total: 10), downloads: downloads)), 10)
        // The catalog ended: it stays counted.
        XCTAssertEqual(progress.update(Work(covers: .init(done: 10, total: 10), downloads: downloads)), 30)
        XCTAssertEqual(progress.update(Work(downloads: .init(done: 3_500_000, total: 7_000_000))), 65)
        XCTAssertEqual(progress.update(Work(downloads: .init(done: 7_000_000, total: 7_000_000))), 99)
        XCTAssertNil(progress.update(Work()))
    }

    func testItGoesBackOnlyForMoreToDo() {
        var progress = SyncProgress()
        XCTAssertEqual(progress.update(Work(downloads: .init(done: 500, total: 1000))), 50)
        XCTAssertEqual(progress.update(Work(downloads: .init(done: 400, total: 1000))), 50)
        XCTAssertEqual(progress.update(Work(downloads: .init(done: 500, total: 2000))), 25)
    }

    func testABatchCountsWhatItFinished() {
        var batch = DownloadBatch()
        batch.update(queue: [("a", 100), ("b", 300), ("c", nil)]) { _ in false }
        XCTAssertEqual(batch.progress { _ in 0 }.total, 400 + DownloadBatch.typicalBytes)

        // a downloaded, c unwanted; b half way.
        batch.update(queue: [("b", 300)]) { $0 == "a" }
        XCTAssertEqual(batch.progress { $0 == "b" ? 150 : 0 }, .init(done: 250, total: 400))
    }
}
