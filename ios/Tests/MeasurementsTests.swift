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
        XCTAssertEqual(restored.mirror?.delta, -2)
        XCTAssertEqual(restored.mirror?.rate, 8)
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
        XCTAssertEqual(book.difference, 6)
        XCTAssertEqual(try JSONDecoder().decode(Notebook.self, from: JSONEncoder().encode(book)), book)
        XCTAssertTrue(book.begin(.idle, sample(67)))
        book.cancel()
        XCTAssertEqual(book.difference, 6)
        XCTAssertTrue(book.begin(.idle, sample(85, 0, .battery, true)))
        XCTAssertTrue(book.finish(sample(84, 1800, .battery, true)))
        XCTAssertNil(book.difference)
    }

    func testReportsOnlyCompletedAggregateReadings() {
        var book = Notebook()
        XCTAssertTrue(book.begin(.idle, sample(80)))
        XCTAssertTrue(book.finish(sample(79, 1800)))
        XCTAssertTrue(book.begin(.mirror, sample(33)))
        for russian in [true, false] {
            let report = book.report(Words(russian: russian))
            XCTAssertTrue(report.contains("80% → 79%"))
            XCTAssertFalse(report.contains("33%"))
            XCTAssertFalse(report.contains("1798765432"))
            XCTAssertFalse(report.contains("2026"))
            XCTAssertFalse(report.contains("2027"))
        }
    }
}
