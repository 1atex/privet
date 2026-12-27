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
    var charge: String { level.map { "\($0)%" } ?? "—" }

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
            case .unchanged: return w("Изменения пока не видны. Попробуйте дольше.", "No measurable change. Try a longer interval.")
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

struct Notebook: Codable, Equatable {
    private(set) var pending: Start?
    private(set) var idle: Run?
    private(set) var mirror: Run?

    subscript(mode: Mode) -> Run? { mode == .idle ? idle : mirror }
    var hasResults: Bool { idle != nil || mirror != nil }
    var isEmpty: Bool { pending == nil && !hasResults }

    mutating func begin(_ mode: Mode, _ reading: Reading) -> Bool {
        guard pending == nil, reading.valid, reading.power == .battery else { return false }
        pending = Start(mode: mode, reading: reading)
        return true
    }

    mutating func cancel() { pending = nil }

    mutating func finish(_ reading: Reading) -> Bool {
        guard let pending, reading.valid else { return false }
        let run = Run(start: pending.reading, end: reading)
        if pending.mode == .idle { idle = run } else { mirror = run }
        self.pending = nil
        return true
    }

    var difference: Double? {
        guard let idle, let mirror, idle.start.lowPower == mirror.start.lowPower,
              let a = idle.rate, let b = mirror.rate else { return nil }
        return b - a
    }

    func comparison(_ w: Words) -> String? {
        guard let idle, let mirror else { return nil }
        if idle.start.lowPower != mirror.start.lowPower {
            return w("Сравните при одинаковом энергосбережении.", "Repeat with the same Low Power Mode setting.")
        }
        guard let difference else { return nil }
        let sign = difference >= 0.05 ? "+" : ""
        let value = abs(difference) < 0.05 ? 0 : difference
        return "\(w("С трансляцией", "With mirroring"))  \(sign)\(w.decimal(value)) \(w.rateUnit)"
    }

    // Explicit allowlist. Do not serialize dates, pending samples, device
    // information, free text, or the on-disk notebook into the share sheet.
    func report(_ w: Words) -> String {
        var lines = [w("Привет · Расход заряда iPhone", "Privet · iPhone battery drain")]
        for mode in Mode.allCases {
            guard let run = self[mode] else { continue }
            lines += ["", mode.label(w), run.summary(w), run.estimate(w),
                      "\(w("Питание", "Power"))  \(run.start.power.label(w)) → \(run.end.power.label(w))",
                      "\(w("Нагрев системы", "Thermal state"))  \(run.start.heat.label(w)) → \(run.end.heat.label(w))",
                      "\(w("Энергосбережение", "Low Power Mode"))  \(run.start.saver(w)) → \(run.end.saver(w))"]
        }
        if let comparison = comparison(w) { lines += ["", comparison] }
        lines += ["", w("Оценка по двум ручным замерам за интервал. Расход всего телефона в процентных пунктах за час.",
                        "Estimated whole-device drain in percentage points per hour from two manual readings per interval.")]
        return lines.joined(separator: "\n")
    }
}
