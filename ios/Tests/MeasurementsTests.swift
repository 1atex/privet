import XCTest
@testable import Measurements

final class MeasurementsTests: XCTestCase {
    private func sample(_ percent: Int?, _ seconds: TimeInterval = 0,
                        _ power: Power = .battery, _ low: Bool = false) -> Reading {
        Reading(time: Date(timeIntervalSince1970: 1_798_765_432 + seconds), level: percent,
                power: power, heat: .nominal, lowPower: low)
    }

    func testUnavailableGaugeIsNotZero() {
        XCTAssertNil(Reading.percent(-1))
        XCTAssertNil(Reading.percent(.nan))
        XCTAssertNil(Reading.percent(1.2))
        XCTAssertEqual(Reading.percent(0), 0)
        XCTAssertEqual(Reading.percent(0.7951), 80)
        XCTAssertEqual(Reading.percent(1), 100)
    }

    func testRejectsUnavailableStartsAndRetainsPendingOnFailure() throws {
        var book = Notebook()
        XCTAssertFalse(book.begin(.idle, sample(nil)))
        XCTAssertFalse(book.begin(.idle, sample(87, 0, .plugged)))
        XCTAssertFalse(book.begin(.idle, sample(100, 0, .full)))
        XCTAssertTrue(book.begin(.mirror, sample(82)))
        XCTAssertFalse(book.begin(.idle, sample(78)))
        XCTAssertFalse(book.finish(sample(nil, 900)))
        let data = try JSONEncoder().encode(book)
        var restored = try JSONDecoder().decode(Notebook.self, from: data)
        XCTAssertEqual(book, restored)
        XCTAssertTrue(restored.finish(sample(80, 900)))
        XCTAssertEqual(restored.entries.first?.mode, .mirror)
        XCTAssertEqual(restored.entries.first?.run.delta, -2)
        XCTAssertEqual(restored.entries.first?.run.rate, 8)
        XCTAssertNil(restored.pending)
        XCTAssertFalse(restored.finish(sample(70, 1800)))
    }

    func testExclusionsPreserveRawDifference() {
        for (end, reason) in [(sample(80, 899), Run.Exclusion.short),
                              (sample(80, 0), .clock), (sample(80, -1), .clock),
                              (sample(80, 86_401), .clock), (sample(91, 900), .increased),
                              (sample(90, 900), .unchanged), (sample(80, 900, .unknown), .power),
                              (sample(80, 900, .plugged), .power), (sample(nil, 900), .unavailable),
                              (sample(80, 900, .battery, true), .saver)] {
            let run = Run(start: sample(90), end: end)
            XCTAssertEqual(run.exclusion, reason)
            XCTAssertNil(run.rate)
            XCTAssertEqual(run.delta, end.level.map { $0 - 90 })
        }
    }

    func testComparisonNormalizesDurationAndSeparatesModes() throws {
        var book = Notebook()
        XCTAssertTrue(book.begin(.idle, sample(90)))
        XCTAssertTrue(book.finish(sample(89, 1800)))
        XCTAssertTrue(book.begin(.mirror, sample(88)))
        XCTAssertTrue(book.finish(sample(86, 900)))
        XCTAssertEqual(book.comparison(lowPower: false).difference, 6)
        XCTAssertEqual(try JSONDecoder().decode(Notebook.self, from: JSONEncoder().encode(book)), book)
        XCTAssertTrue(book.begin(.idle, sample(67)))
        book.cancel()
        XCTAssertEqual(book.comparison(lowPower: false).difference, 6)
        XCTAssertTrue(book.begin(.idle, sample(85, 0, .battery, true)))
        XCTAssertTrue(book.finish(sample(84, 1800, .battery, true)))
        XCTAssertNil(book.comparison(lowPower: true).difference)
        XCTAssertEqual(book.comparison(lowPower: true).idle.count, 1)
        XCTAssertEqual(book.comparison(lowPower: false).difference, 6)
    }

    func testReportsOnlyCompletedAggregateReadings() {
        var book = Notebook()
        XCTAssertTrue(book.begin(.idle, sample(80)))
        XCTAssertTrue(book.finish(sample(79, 1800)))
        XCTAssertTrue(book.begin(.mirror, sample(33)))
        for russian in [true, false] {
            let report = book.comparison(lowPower: false).report(Words(russian: russian))
            XCTAssertTrue(report.contains(russian ? "Без трансляции" : "Idle"))
            XCTAssertFalse(report.contains(book.entries[0].id.uuidString))
            XCTAssertFalse(report.contains("80%"))
            XCTAssertFalse(report.contains("79%"))
            XCTAssertFalse(report.contains("33%"))
            XCTAssertFalse(report.contains("1798765432"))
            XCTAssertFalse(report.contains("2026"))
            XCTAssertFalse(report.contains("2027"))
        }
    }

    func testVersionOneMigrationPreservesBothRunsAndStart() throws {
        let legacy = """
        {
          "idle":{"start":{"time":10,"level":90,"power":"battery","heat":"nominal","lowPower":false},
                  "end":{"time":1810,"level":89,"power":"battery","heat":"fair","lowPower":false}},
          "mirror":{"start":{"time":2000,"level":88,"power":"battery","heat":"fair","lowPower":false},
                    "end":{"time":3800,"level":85,"power":"battery","heat":"fair","lowPower":false}},
          "pending":{"mode":"idle","reading":{"time":4000,"level":84,"power":"battery","heat":"nominal","lowPower":true}}
        }
        """
        let decoder = JSONDecoder()
        var book = try decoder.decode(Notebook.self, from: Data(legacy.utf8))
        XCTAssertEqual(book.entries.map(\.mode), [.mirror, .idle])
        XCTAssertEqual(book.pending?.reading.level, 84)
        XCTAssertEqual(book.comparison(lowPower: false).difference, 4)
        let encoded = try JSONEncoder().encode(book)
        XCTAssertEqual(try decoder.decode(Notebook.self, from: encoded), book)
        XCTAssertTrue(book.finish(Reading(time: Date(timeIntervalSinceReferenceDate: 5800),
                                          level: 83, power: .battery, heat: .nominal, lowPower: true)))
        XCTAssertEqual(book.entries.count, 3)
        XCTAssertEqual(book.comparison(lowPower: true).idle.rate, 2)
    }

    func testUnknownVersionAndDuplicateIdentifiersAreRejected() throws {
        let decoder = JSONDecoder()
        for bad in [#"{"version":3,"entries":[]}"#, #"{"entries":[]}"#, #"{"version":2}"#] {
            XCTAssertThrowsError(try decoder.decode(Notebook.self, from: Data(bad.utf8)))
        }
        let entry = Entry(mode: .idle, run: Run(start: sample(80), end: sample(79, 900)))
        let duplicate = String(decoding: try JSONEncoder().encode([entry, entry]), as: UTF8.self)
        let data = Data("{\"version\":2,\"entries\":\(duplicate)}".utf8)
        XCTAssertThrowsError(try decoder.decode(Notebook.self, from: data))
    }

    func testWeightedComparisonIncludesUnchangedTimeButNotInvalidIntervals() {
        var book = Notebook()
        let endings: [(Int, TimeInterval, Power)] = [
            (98, 900, .battery), (97, 2700, .battery), (100, 900, .battery),
            (75, 120, .battery), (75, 900, .plugged), (75, -20, .battery)
        ]
        for (level, seconds, power) in endings {
            XCTAssertTrue(book.begin(.idle, sample(100)))
            XCTAssertTrue(book.finish(sample(level, seconds, power)))
        }
        let totals = book.comparison(lowPower: false).idle
        XCTAssertEqual(totals.count, 3)
        XCTAssertEqual(totals.unchanged, 1)
        XCTAssertEqual(totals.seconds, 4500)
        XCTAssertEqual(totals.drop, 5)
        XCTAssertEqual(totals.rate, 4)
        XCTAssertEqual(book.entries.count, 6)
        XCTAssertTrue(book.begin(.mirror, sample(75)))
        XCTAssertTrue(book.finish(sample(75, 1800)))
        XCTAssertNil(book.comparison(lowPower: false).mirror.rate)
        XCTAssertNil(book.comparison(lowPower: false).difference)
    }

    func testManualOmissionDeletionAndPendingAreIndependent() throws {
        var book = Notebook()
        for level in [80, 70] {
            XCTAssertTrue(book.begin(.mirror, sample(level)))
            XCTAssertTrue(book.finish(sample(level - 1, 1800)))
        }
        let id = try XCTUnwrap(book.entries.first?.id)
        XCTAssertTrue(book.begin(.idle, sample(65)))
        book.toggleOmission(id)
        XCTAssertEqual(book.comparison(lowPower: false).mirror.count, 1)
        XCTAssertEqual(try JSONDecoder().decode(Notebook.self, from: JSONEncoder().encode(book)), book)
        book.toggleOmission(id)
        XCTAssertEqual(book.comparison(lowPower: false).mirror.count, 2)
        book.remove(id)
        book.remove(id)
        XCTAssertEqual(book.entries.count, 1)
        XCTAssertTrue(book.pending != nil)
        book.remove(try XCTUnwrap(book.entries.first?.id))
        XCTAssertFalse(book.isEmpty)
        book.cancel()
        XCTAssertTrue(book.isEmpty)
    }
}
