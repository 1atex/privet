import SwiftUI
import UIKit

@main
struct PrivetApp: App {
    var body: some Scene {
        WindowGroup { Dashboard() }
    }
}

@MainActor
enum Gauge {
    static func sample() -> Reading {
        let device = UIDevice.current
        let previous = device.isBatteryMonitoringEnabled
        device.isBatteryMonitoringEnabled = true
        defer { device.isBatteryMonitoringEnabled = previous }
        let power: Power
        switch device.batteryState {
        case .unplugged: power = .battery
        case .charging: power = .plugged
        case .full: power = .full
        default: power = .unknown
        }
        let info = ProcessInfo.processInfo
        let heat: Heat
        switch info.thermalState {
        case .nominal: heat = .nominal
        case .fair: heat = .fair
        case .serious: heat = .serious
        case .critical: heat = .critical
        @unknown default: heat = .unknown
        }
        return Reading(time: Date(), level: Reading.percent(device.batteryLevel), power: power,
                       heat: heat, lowPower: info.isLowPowerModeEnabled)
    }
}

enum Storage {
    static func location() throws -> URL {
        var folder = URL.applicationSupportDirectory.appending(path: "Measurements", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        return folder.appending(path: "samples.json")
    }

    static func read() throws -> Notebook {
        let url = try location()
        guard FileManager.default.fileExists(atPath: url.path) else { return Notebook() }
        return try JSONDecoder().decode(Notebook.self, from: Data(contentsOf: url))
    }

    static func store(_ book: Notebook) throws {
        let url = try location()
        if book.isEmpty {
            if FileManager.default.fileExists(atPath: url.path) { try FileManager.default.removeItem(at: url) }
        } else {
            try JSONEncoder().encode(book).write(to: url, options: [.atomic, .completeFileProtection])
        }
    }
}

let violet = Color(red: 0.81, green: 0.72, blue: 1)
let mint = Color(red: 0.55, green: 0.92, blue: 0.84)
private let ink = Color(red: 0.12, green: 0.10, blue: 0.20)

private enum Page { case measure, compare, journal }

private struct Dashboard: View {
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var phase
    @Environment(\.colorScheme) private var scheme
    @State private var sample: Reading?
    @State private var book = Notebook()
    @State private var mode = Mode.idle
    @State private var guide = false
    @State private var erase = false
    @State private var loadFailed = false
    @State private var notice: String?
    @State private var page = Page.measure
    @State private var lowPower = false
    @State private var proposed: Reading?
    @State private var loaded = false

    private var w: Words { Words(russian: locale.language.languageCode?.identifier == "ru") }
    private var accent: Color { scheme == .dark ? violet : Color(red: 0.34, green: 0.19, blue: 0.63) }

    var body: some View {
        TabView(selection: $page) {
            measurement.tabItem { Label(w("Замер", "Measure"), systemImage: "gauge.with.dots.needle.67percent") }
                .tag(Page.measure)
            ComparisonPage(book: book, w: w, lowPower: $lowPower)
                .tabItem { Label(w("Сравнение", "Compare"), systemImage: "chart.bar.fill") }
                .tag(Page.compare)
            JournalPage(entries: book.entries, w: w, onDelete: remove, onToggle: toggle)
                .tabItem { Label(w("Дневник", "Journal"), systemImage: "book.closed.fill") }
                .tag(Page.journal)
        }
        .tint(accent)
        .alert(w("Замеры", "Measurements"), isPresented: Binding(
            get: { notice != nil }, set: { if !$0 { notice = nil } }
        )) {
            Button("OK") { notice = nil }
        } message: { Text(notice ?? "") }
        .task { if !loaded { load() } }
        .onChange(of: phase) { _, value in
            if value == .active { sample = Gauge.sample() }
        }
    }

    private var measurement: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 16) {
                    if let sample { overview(sample) }
                    if loadFailed {
                        VStack(alignment: .leading, spacing: 12) {
                            Text(w("Не удалось прочитать замеры. Повторите попытку или удалите повреждённые данные.", "Could not read the saved measurements. Retry or erase the saved data."))
                            Button(w("Повторить", "Retry")) { load() }
                        }.panel()
                    } else if loaded {
                        controls
                        if let entry = book.entries.first {
                            latest(entry)
                        }
                    } else {
                        ProgressView()
                    }
                    Button { guide = true } label: {
                        Label(w("Подключение и раскладки", "Connection and keyboards"), systemImage: "keyboard")
                            .frame(maxWidth: .infinity, minHeight: 44)
                    }
                    if !book.isEmpty || loadFailed {
                        Button(w("Удалить все замеры", "Erase all measurements"), role: .destructive) { erase = true }
                            .frame(minHeight: 44)
                    }
                }
                .padding()
                .frame(maxWidth: 620)
                .frame(maxWidth: .infinity)
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle(w("Привет", "Privet"))
            .toolbar {
                Button { guide = true } label: {
                    Label(w("Справка", "Guide"), systemImage: "questionmark.circle")
                }
            }
            .sheet(isPresented: $guide) { Guide(w: w) }
            .confirmationDialog(w("Удалить замеры с этого iPhone?", "Erase measurements on this iPhone?"),
                                isPresented: $erase, titleVisibility: .visible) {
                Button(w("Удалить", "Erase"), role: .destructive) { save(Notebook()) }
            }
            .alert(w("Сохранить без оценки?", "Save without a rate?"), isPresented: Binding(
                get: { proposed != nil }, set: { if !$0 { proposed = nil } }
            ), presenting: proposed) { reading in
                Button(w("Сохранить", "Save")) { finish(reading) }
                Button(w("Продолжить замер", "Keep measuring"), role: .cancel) {}
            } message: { reading in
                if let pending = book.pending {
                    let run = Run(start: pending.reading, end: reading)
                    Text(run.estimate(w))
                }
            }
        }
    }

    private func load() {
        sample = Gauge.sample()
        do {
            book = try Storage.read()
            mode = book.pending?.mode ?? mode
            lowPower = book.entries.first(where: { $0.eligible })?.run.start.lowPower ?? sample?.lowPower ?? false
            loaded = true
            loadFailed = false
        } catch { loadFailed = true }
    }

    @discardableResult private func save(_ next: Notebook) -> Bool {
        do {
            try Storage.store(next)
            book = next
            loaded = true
            loadFailed = false
            return true
        } catch {
            notice = w("Не удалось сохранить изменения. Данные остались прежними.",
                       "Could not save changes. Your previous data is unchanged.")
            return false
        }
    }

    private func remove(_ id: UUID) {
        var next = book
        next.remove(id)
        save(next)
    }

    private func toggle(_ id: UUID) {
        var next = book
        next.toggleOmission(id)
        save(next)
    }

    private func finish(_ reading: Reading) {
        var next = book
        guard next.finish(reading) else {
            notice = w("Заряд пока недоступен. Начало сохранено.", "Level unavailable. Your starting reading is saved.")
            return
        }
        if save(next), let entry = next.entries.first, entry.eligible {
            lowPower = entry.run.start.lowPower
        }
    }

    private func measure() {
        let now = Gauge.sample()
        sample = now
        if let pending = book.pending {
            let run = Run(start: pending.reading, end: now)
            if run.exclusion == .short || run.exclusion == .unchanged {
                proposed = now
            } else {
                finish(now)
            }
            return
        }
        var next = book
        if !next.begin(mode, now) {
            notice = now.valid ? w("Отключите зарядку и проверьте питание.", "Unplug the phone and check the power source.")
                : w("Нет показаний батареи. Нужен физический iPhone.", "No battery reading. Use a physical iPhone.")
            return
        }
        save(next)
    }

    private func overview(_ reading: Reading) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label(reading.power.label(w), systemImage: reading.power == .plugged ? "bolt.fill" : "iphone").font(.headline)
                Spacer()
                Button { sample = Gauge.sample() } label: {
                    Image(systemName: "arrow.clockwise").frame(width: 44, height: 44)
                        .background(.white.opacity(0.13), in: Circle())
                }
                .accessibilityLabel(w("Обновить показания", "Refresh reading"))
                .tint(.white)
            }
            Text(reading.charge)
                .font(.system(.largeTitle, design: .rounded, weight: .bold)).monospacedDigit()
                .accessibilityLabel(reading.valid ? reading.charge : w("Заряд недоступен", "Level unavailable"))
            if let level = reading.level {
                ProgressView(value: Double(level), total: 100).tint(mint).accessibilityHidden(true)
            } else {
                Text(w("Уровень заряда недоступен. Для замеров нужен iPhone.", "Battery unavailable. Use a physical iPhone."))
            }
            Group {
                LabeledContent(w("Нагрев системы", "Thermal state"), value: reading.heat.label(w))
                LabeledContent(w("Энергосбережение", "Low Power Mode"), value: reading.saver(w))
            }.font(.subheadline.weight(.medium))
            Text("\(w("Замер в", "Read at")) \(reading.time.formatted(date: .omitted, time: .shortened))")
                .font(.footnote).foregroundStyle(violet)
        }
        .padding(22)
        .foregroundStyle(.white, .white)
        .background(LinearGradient(colors: [Color(red: 0.23, green: 0.17, blue: 0.36), ink],
                                   startPoint: .topLeading, endPoint: .bottomTrailing),
                    in: RoundedRectangle(cornerRadius: 32, style: .continuous))
    }

    private var controls: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let pending = book.pending {
                Label(pending.mode.label(w), systemImage: "stopwatch").sectionTitle()
                Text("\(pending.reading.charge) · \(pending.reading.time.formatted(date: .abbreviated, time: .shortened))")
                    .monospacedDigit()
                let earliest = pending.reading.time.addingTimeInterval(900)
                let time = earliest.formatted(date: .omitted, time: .shortened)
                Text(w("Начало сохранено. Завершите после \(time). Чем дольше замер, тем меньше влияет округление.",
                       "Start saved. Finish after \(time). Longer runs reduce the effect of rounding."))
                    .font(.subheadline).foregroundStyle(.secondary)
            } else {
                Text(w("Замер расхода", "Measure drain")).sectionTitle()
                ForEach(Mode.allCases, id: \.self) { value in
                    Button { mode = value } label: {
                        HStack(spacing: 12) {
                            Image(systemName: value == .mirror ? "display" : "iphone")
                                .frame(width: 24).accessibilityHidden(true)
                            Text(value.label(w)).font(.headline).multilineTextAlignment(.leading)
                            Spacer(minLength: 4)
                            Image(systemName: value == mode ? "checkmark.circle.fill" : "circle")
                                .accessibilityHidden(true)
                        }
                        .padding(.horizontal, 14).padding(.vertical, 12)
                        .frame(minHeight: 48)
                        .background(accent.opacity(value == mode ? 0.15 : 0.05), in: RoundedRectangle(cornerRadius: 16))
                    }
                    .accessibilityAddTraits(value == mode ? .isSelected : [])
                }
                Text(mode == .idle
                     ? w("Остановите трансляцию на ПК. Отключите зарядку и оставьте экран включённым.",
                         "Stop mirroring on the PC. Unplug the phone and leave its screen on.")
                     : w("Отключите «Эко» на ПК, запустите трансляцию и оставьте вкладку «Экран» открытой. Отсоедините зарядку.",
                         "Disable Eco on the PC, start mirroring and keep the Screen tab visible. Unplug the phone."))
                    .font(.subheadline).foregroundStyle(.secondary)
                Label(w("От 15 минут на режим", "At least 15 min per mode"), systemImage: "clock")
                    .font(.footnote.weight(.medium))
            }
            Button(action: measure) {
                Label(book.pending == nil ? w("Начать замер", "Start measurement") : w("Завершить замер", "Finish measurement"),
                      systemImage: book.pending == nil ? "play.fill" : "checkmark")
                    .font(.headline).frame(maxWidth: .infinity, minHeight: 32)
                    .foregroundStyle(ink)
            }
            .buttonStyle(.borderedProminent).controlSize(.large).tint(book.pending == nil ? violet : mint)
            .buttonBorderShape(.capsule)
            if book.pending != nil {
                Button(w("Отменить замер", "Cancel measurement"), role: .destructive) {
                    var next = book
                    next.cancel()
                    save(next)
                }.frame(maxWidth: .infinity, minHeight: 44)
            }
        }.panel()
    }

    private func latest(_ entry: Entry) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(w("Последний замер", "Latest run")).sectionTitle()
            Text(entry.mode.label(w)).font(.headline)
            Text(entry.run.summary(w)).monospacedDigit()
            Text(entry.run.estimate(w)).font(.subheadline.weight(.medium)).foregroundStyle(accent)
            Button { page = .journal } label: {
                Label(w("Открыть дневник", "Open journal"), systemImage: "book.closed")
                    .frame(minHeight: 44)
            }
        }.panel()
    }
}

extension View {
    func sectionTitle() -> some View {
        font(.title2.bold()).accessibilityAddTraits(.isHeader)
    }
    func panel() -> some View {
        padding(20).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(uiColor: .secondarySystemGroupedBackground),
                        in: RoundedRectangle(cornerRadius: 26, style: .continuous))
    }
}
