import Foundation

struct Words {
    let russian: Bool

    func callAsFunction(_ ru: String, _ en: String) -> String { russian ? ru : en }

    func decimal(_ value: Double) -> String {
        String(format: "%.1f", locale: Locale(identifier: russian ? "ru_RU" : "en_US"), value)
    }

    func minutes(_ seconds: TimeInterval) -> String {
        let unit = self("мин", "min")
        return seconds < 60 ? "< 1 \(unit)" : "\(Int(seconds / 60)) \(unit)"
    }

    var rateUnit: String { self("п. п./ч", "pp/h") }
}

enum Mode: String, Codable, CaseIterable {
    case idle, mirror

    func label(_ w: Words) -> String {
        self == .idle ? w("Без трансляции", "Idle") : w("Трансляция", "Mirroring")
    }
}

enum Power: String, Codable {
    case battery, plugged, full, unknown

    func label(_ w: Words) -> String {
        switch self {
        case .battery: return w("От батареи", "On battery")
        case .plugged: return w("Заряжается", "Charging")
        case .full: return w("Заряжен", "Fully charged")
        case .unknown: return w("Питание неизвестно", "Power unknown")
        }
    }
}

enum Heat: String, Codable {
    case nominal, fair, serious, critical, unknown

    func label(_ w: Words) -> String {
        switch self {
        case .nominal: return w("В норме", "Nominal")
        case .fair: return w("Умеренный", "Fair")
        case .serious: return w("Высокий", "Serious")
        case .critical: return w("Критический", "Critical")
        case .unknown: return w("Неизвестен", "Unknown")
        }
    }
}

struct Reading: Codable, Equatable {
    let time: Date
    let level: Int?
    let power: Power
    let heat: Heat
    let lowPower: Bool

    static func percent(_ value: Float) -> Int? {
        guard value.isFinite, (0...1).contains(value) else { return nil }
        return Int((value * 100).rounded())
    }

    var valid: Bool { level.map { (0...100).contains($0) } ?? false }
    var charge: String {
        guard valid, let level else { return "—" }
        return "\(level)%"
    }

    func saver(_ w: Words) -> String {
        lowPower ? w("Вкл.", "On") : w("Выкл.", "Off")
    }
}

struct Start: Codable, Equatable {
    let mode: Mode
    let reading: Reading
}

struct Run: Codable, Equatable {
    let start: Reading
    let end: Reading
    var seconds: TimeInterval { end.time.timeIntervalSince(start.time) }
    var delta: Int? {
        guard start.valid, end.valid, let a = start.level, let b = end.level else { return nil }
        return b - a
    }

    // The sample interval uses wall time, so never infer a rate after an
    // implausible interval. The battery gauge is too coarse for short runs.
    enum Exclusion: String {
        case unavailable, power, clock, short, saver, increased, unchanged

        func label(_ w: Words) -> String {
            switch self {
            case .unavailable: return w("Уровень заряда неизвестен.", "Battery level unavailable.")
            case .power: return w("Нужно питание от батареи в обоих замерах.", "Both readings must be on battery.")
            case .clock: return w("Проверьте время. Интервал должен быть в пределах суток.", "Check the clock. Use an interval of up to a day.")
            case .short: return w("Для оценки расхода нужно хотя бы 15 минут.", "Measure for at least 15 minutes to estimate drain.")
            case .saver: return w("Режим энергосбережения изменился.", "Low Power Mode changed.")
            case .increased: return w("Заряд вырос. Повторите без зарядки.", "Charge increased. Repeat without charging.")
            case .unchanged: return w("Процент не изменился. Это не означает нулевой расход.", "No visible change. The phone may still have used power.")
            }
        }
    }

    var exclusion: Exclusion? {
        guard let delta else { return .unavailable }
        guard start.power == .battery, end.power == .battery else { return .power }
        guard seconds > 0, seconds <= 86_400 else { return .clock }
        guard start.lowPower == end.lowPower else { return .saver }
        guard delta <= 0 else { return .increased }
        guard seconds >= 900 else { return .short }
        return delta == 0 ? .unchanged : nil
    }

    var rate: Double? {
        guard exclusion == nil, let delta else { return nil }
        return Double(-delta) * 3600 / seconds
    }

    func summary(_ w: Words) -> String {
        let elapsed = seconds > 0 && seconds <= 86_400 ? w.minutes(seconds) : "—"
        let change = delta.map { "\($0 > 0 ? "+" : "")\($0) \(w("п. п.", "pp"))" } ?? "—"
        return "\(start.charge) → \(end.charge)  ·  \(change)  ·  \(elapsed)"
    }

    func estimate(_ w: Words) -> String {
        if let rate { return "≈ \(w.decimal(rate)) \(w.rateUnit)" }
        return exclusion?.label(w) ?? "—"
    }
}

struct Entry: Codable, Equatable, Identifiable {
    let id: UUID
    let mode: Mode
    let run: Run
    var omitted: Bool

    init(mode: Mode, run: Run) {
        id = UUID()
        self.mode = mode
        self.run = run
        omitted = false
    }

    // Dropping unchanged intervals would systematically inflate pooled drain.
    // Keep their elapsed time without claiming their individual drain was zero.
    var eligible: Bool {
        !omitted && (run.exclusion == nil || run.exclusion == .unchanged)
    }
}

struct Totals: Equatable {
    private(set) var count = 0
    private(set) var seconds: TimeInterval = 0
    private(set) var drop = 0
    private(set) var unchanged = 0

    mutating func add(_ entry: Entry) {
        guard entry.eligible, let delta = entry.run.delta else { return }
        count += 1
        seconds += entry.run.seconds
        drop -= delta
        if delta == 0 { unchanged += 1 }
    }

    var rate: Double? {
        guard seconds > 0, drop > 0 else { return nil }
        return Double(drop) * 3600 / seconds
    }

    func description(_ w: Words) -> String {
        guard count > 0 else { return w("Нет подходящих замеров", "No qualifying measurements") }
        let change = drop == 0 ? "0" : "−\(drop)"
        return "\(w("Замеров", "Runs")) \(count)  ·  \(w.minutes(seconds))  ·  \(change) \(w("п. п.", "pp"))"
    }

    func estimate(_ w: Words) -> String {
        guard let rate else {
            return count == 0 ? "—" : w("Нет видимого снижения", "No visible drop")
        }
        return "≈ \(w.decimal(rate)) \(w.rateUnit)"
    }
}

struct Comparison {
    let lowPower: Bool
    private(set) var idle = Totals()
    private(set) var mirror = Totals()

    init(entries: [Entry], lowPower: Bool) {
        self.lowPower = lowPower
        for entry in entries where entry.run.start.lowPower == lowPower {
            switch entry.mode {
            case .idle: idle.add(entry)
            case .mirror: mirror.add(entry)
            }
        }
    }

    var count: Int { idle.count + mirror.count }
    var difference: Double? {
        guard let a = idle.rate, let b = mirror.rate else { return nil }
        return b - a
    }

    func contrast(_ w: Words) -> String? {
        guard let difference else { return nil }
        if abs(difference) < 0.05 {
            return w("После округления расход совпадает.", "Drain estimates match after rounding.")
        }
        let sign = difference > 0 ? "+" : "−"
        return "\(w("С трансляцией", "With mirroring"))  ≈ \(sign)\(w.decimal(abs(difference))) \(w.rateUnit)"
    }

    // Share only the displayed totals. Never encode the notebook, timestamps,
    // identifiers, skipped readings or individual sessions into the share sheet.
    func report(_ w: Words) -> String {
        let saver = lowPower ? w("включено", "on") : w("выключено", "off")
        var lines = [w("Привет · Расход заряда iPhone", "Privet · iPhone battery drain"),
                     "\(w("Энергосбережение", "Low Power Mode"))  \(saver)"]
        for (mode, totals) in [(Mode.idle, idle), (Mode.mirror, mirror)] where totals.count > 0 {
            lines += ["", mode.label(w), totals.description(w), totals.estimate(w)]
            if totals.unchanged > 0 {
                lines.append("\(w("Без видимого снижения", "No visible drop"))  \(totals.unchanged)")
            }
        }
        if let text = contrast(w) { lines += ["", text] }
        lines += ["", w("Оценка расхода всего телефона по целым процентам. Скорость указана в процентных пунктах за час.",
                        "Whole-device estimates from rounded battery levels, in percentage points per hour.")]
        return lines.joined(separator: "\n")
    }
}

struct Notebook: Codable, Equatable {
    private(set) var pending: Start?
    private(set) var entries: [Entry] = []
    var isEmpty: Bool { pending == nil && entries.isEmpty }

    init() {}

    private enum Keys: String, CodingKey { case version, pending, entries, idle, mirror }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        pending = try c.decodeIfPresent(Start.self, forKey: .pending)
        let version = try c.decodeIfPresent(Int.self, forKey: .version) ?? 1
        switch version {
        case 1:
            // Version 1 omitted nil keys, including its version marker.
            guard !c.contains(.entries) else {
                throw DecodingError.dataCorruptedError(forKey: .entries, in: c, debugDescription: "Missing format version")
            }
            if let idle = try c.decodeIfPresent(Run.self, forKey: .idle) {
                entries.append(Entry(mode: .idle, run: idle))
            }
            if let mirror = try c.decodeIfPresent(Run.self, forKey: .mirror) {
                entries.append(Entry(mode: .mirror, run: mirror))
            }
            entries.sort { $0.run.end.time > $1.run.end.time }
        case 2:
            entries = try c.decode([Entry].self, forKey: .entries)
            guard Set(entries.map(\.id)).count == entries.count else {
                throw DecodingError.dataCorruptedError(forKey: .entries, in: c, debugDescription: "Duplicate entry")
            }
        default:
            throw DecodingError.dataCorruptedError(forKey: .version, in: c, debugDescription: "Unsupported format")
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(2, forKey: .version)
        try c.encodeIfPresent(pending, forKey: .pending)
        try c.encode(entries, forKey: .entries)
    }

    mutating func begin(_ mode: Mode, _ reading: Reading) -> Bool {
        guard pending == nil, reading.valid, reading.power == .battery else { return false }
        pending = Start(mode: mode, reading: reading)
        return true
    }

    mutating func cancel() { pending = nil }

    mutating func finish(_ reading: Reading) -> Bool {
        guard let pending, reading.valid else { return false }
        let run = Run(start: pending.reading, end: reading)
        entries.insert(Entry(mode: pending.mode, run: run), at: 0)
        self.pending = nil
        return true
    }

    mutating func remove(_ id: UUID) {
        entries.removeAll { $0.id == id }
    }

    mutating func toggleOmission(_ id: UUID) {
        guard let i = entries.firstIndex(where: { $0.id == id }) else { return }
        entries[i].omitted.toggle()
    }

    func comparison(lowPower: Bool) -> Comparison {
        Comparison(entries: entries, lowPower: lowPower)
    }
}
