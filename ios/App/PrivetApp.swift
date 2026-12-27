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

private let violet = Color(red: 0.81, green: 0.72, blue: 1)
private let mint = Color(red: 0.55, green: 0.92, blue: 0.84)
private let ink = Color(red: 0.12, green: 0.10, blue: 0.20)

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

    private var w: Words { Words(russian: locale.language.languageCode?.identifier == "ru") }
    private var accent: Color { scheme == .dark ? violet : Color(red: 0.34, green: 0.19, blue: 0.63) }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 16) {
                    if let sample { overview(sample) }
                    if loadFailed {
                        VStack(alignment: .leading, spacing: 12) {
                            Text(w("Не удалось прочитать замеры. Повторите попытку или удалите повреждённые данные.", "Could not read the saved measurements. Retry or erase the saved data."))
                            Button(w("Повторить", "Retry")) { load() }
                        }.panel()
                    } else {
                        controls
                        results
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
            .alert(w("Замеры", "Measurements"), isPresented: Binding(
                get: { notice != nil }, set: { if !$0 { notice = nil } }
            )) {
                Button("OK") { notice = nil }
            } message: { Text(notice ?? "") }
            .task { load() }
            .onChange(of: phase) { _, value in
                if value == .active { sample = Gauge.sample() }
            }
        }
        .tint(accent)
    }

    private func load() {
        sample = Gauge.sample()
        do {
            book = try Storage.read()
            mode = book.pending?.mode ?? mode
            loadFailed = false
        } catch { loadFailed = true }
    }

    private func save(_ next: Notebook) {
        do {
            try Storage.store(next)
            book = next
            loadFailed = false
        } catch {
            notice = w("Сохранение не удалось. Предыдущий замер оставлен без изменений.",
                       "Could not save your reading. The previous measurement is unchanged.")
        }
    }

    private func measure() {
        let now = Gauge.sample()
        sample = now
        var next = book
        if next.pending != nil {
            guard next.finish(now) else {
                notice = w("Заряд пока недоступен. Начало сохранено.", "Level unavailable. Your starting reading is saved.")
                return
            }
        } else if !next.begin(mode, now) {
            notice = now.valid ? w("Отключите зарядку и проверьте питание.", "Unplug the phone and check the power source.")
                : w("Нет показаний батареи. Нужен физический iPhone.", "No battery reading. Use a physical iPhone.")
            return
        }
        save(next)
    }

    private func overview(_ reading: Reading) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label(reading.power.label(w), systemImage: "battery.75percent").font(.headline)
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
                Text(w("Начало сохранено. Вернитесь через 15–30 минут. Можно закрыть приложение.",
                       "Start saved. Return in 15–30 minutes. You can close the app."))
                    .font(.subheadline).foregroundStyle(.secondary)
            } else {
                Text(w("Замер расхода", "Measure drain")).sectionTitle()
                Picker(w("Режим на ПК", "PC mode"), selection: $mode) {
                    ForEach(Mode.allCases, id: \.self) { value in Text(value.label(w)).tag(value) }
                }.pickerStyle(.menu).buttonStyle(.bordered).controlSize(.large)
                Text(mode == .idle
                     ? w("Остановите трансляцию на ПК. Отключите зарядку и оставьте экран включённым.",
                         "Stop mirroring on the PC. Unplug the phone and leave its screen on.")
                     : w("Запустите трансляцию на ПК и оставьте вкладку «Экран» открытой. Отключите зарядку.",
                         "Start mirroring on the PC and keep the Screen tab visible. Unplug the phone."))
                    .font(.subheadline).foregroundStyle(.secondary)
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

    private var results: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(w("Сравнение", "Comparison")).sectionTitle()
            ForEach(Mode.allCases, id: \.self) { value in
                VStack(alignment: .leading, spacing: 6) {
                    Label(value.label(w), systemImage: value == .idle ? "iphone" : "display")
                        .font(.headline)
                    if let run = book[value] {
                        Text(run.summary(w)).monospacedDigit()
                        Text(run.estimate(w)).foregroundStyle(accent).font(.subheadline.weight(.semibold))
                        DisclosureGroup(w("Условия", "Conditions")) {
                            VStack(alignment: .leading, spacing: 8) {
                                Text(run.start.time.formatted(date: .abbreviated, time: .shortened))
                                LabeledContent(w("Нагрев", "Thermal"), value: "\(run.start.heat.label(w)) → \(run.end.heat.label(w))")
                                LabeledContent(w("Питание", "Power"), value: "\(run.start.power.label(w)) → \(run.end.power.label(w))")
                                LabeledContent(w("Экономия", "Low power"), value: "\(run.start.saver(w)) → \(run.end.saver(w))")
                            }.font(.footnote)
                        }.font(.subheadline)
                    } else {
                        Text(w("Нет замера", "No measurement")).foregroundStyle(.secondary)
                    }
                }
                Divider()
            }
            if let text = book.comparison(w) {
                Text(text).font(.title3.bold()).foregroundStyle(accent)
            }
            Text(w("Расход всего телефона в процентных пунктах за час. Сравнивайте при одинаковой яркости и нагрузке.",
                   "Whole-device drain in percentage points per hour. Match brightness and workload."))
                .font(.footnote).foregroundStyle(.secondary)
            if book.hasResults {
                ShareLink(item: book.report(w)) {
                    Label(w("Поделиться отчётом", "Share report"), systemImage: "square.and.arrow.up")
                        .frame(maxWidth: .infinity, minHeight: 32)
                }.buttonStyle(.bordered).controlSize(.large)
                Text(w("В отчёте нет дат и идентификаторов.", "Dates and identifiers are omitted."))
                    .font(.footnote).foregroundStyle(.secondary)
            }
        }.panel()
    }
}

private extension View {
    func sectionTitle() -> some View {
        font(.title2.bold()).accessibilityAddTraits(.isHeader)
    }
    func panel() -> some View {
        padding(20).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(uiColor: .secondarySystemGroupedBackground),
                        in: RoundedRectangle(cornerRadius: 26, style: .continuous))
    }
}
