import SwiftUI

struct ComparisonPage: View {
    let book: Notebook
    let w: Words
    @Binding var lowPower: Bool
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let summary = book.comparison(lowPower: lowPower)
        NavigationStack {
            ScrollView {
                VStack(spacing: 16) {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(w("Энергосбережение", "Low Power Mode")).font(.headline)
                        Picker(w("Фильтр по энергосбережению", "Filter by Low Power Mode"), selection: $lowPower) {
                            Text(w("Выкл.", "Off")).tag(false)
                            Text(w("Вкл.", "On")).tag(true)
                        }
                        .pickerStyle(.segmented)
                        Text(w("Фильтрует записи дневника. Настройки iPhone не меняются.",
                               "Filters journal entries. Your iPhone settings stay the same."))
                            .font(.footnote).foregroundStyle(.secondary)
                    }.panel()
                    chart(summary)
                    if summary.count > 0 {
                        ShareLink(item: summary.report(w)) {
                            Label(w("Поделиться сводкой", "Share summary"), systemImage: "square.and.arrow.up")
                                .font(.headline).frame(maxWidth: .infinity, minHeight: 32)
                        }
                        .buttonStyle(.bordered).controlSize(.large).buttonBorderShape(.capsule)
                        Text(w("Только итоги для выбранного фильтра. Даты и отдельные замеры остаются на iPhone.",
                               "Only totals for this filter are shared. Dates and individual readings stay on iPhone."))
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    method
                }
                .padding().frame(maxWidth: 620).frame(maxWidth: .infinity)
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle(w("Сравнение", "Compare"))
        }
    }

    private func chart(_ summary: Comparison) -> some View {
        let maximum = max(summary.idle.rate ?? 0, summary.mirror.rate ?? 0)
        return VStack(alignment: .leading, spacing: 20) {
            Text(w("Расход за час", "Hourly drain")).sectionTitle()
            Text(w("Процентные пункты в час по всем подходящим записям.",
                   "Percentage points per hour across all qualifying runs."))
                .font(.subheadline).foregroundStyle(.secondary)
            bar(.idle, summary.idle, maximum)
            bar(.mirror, summary.mirror, maximum)
            Divider()
            if let text = summary.contrast(w) {
                Text(text).font(.title3.bold()).monospacedDigit()
                Text(w("Это разница между двумя оценками расхода всего iPhone. Яркость, приложения и сеть тоже влияют на результат.",
                       "This compares two estimates for the entire iPhone. Brightness, apps and connectivity also affect the result."))
                    .font(.subheadline).foregroundStyle(.secondary)
            } else {
                Label(hint(summary), systemImage: "lightbulb")
                    .font(.subheadline.weight(.medium))
            }
        }.panel()
    }

    private func hint(_ summary: Comparison) -> String {
        if summary.count == 0 {
            if book.comparison(lowPower: !lowPower).count > 0 {
                return w("Есть результаты с другим режимом энергосбережения. Измените фильтр.",
                         "Results exist for the other Low Power Mode setting. Switch the filter.")
            }
            return w("Сделайте по одному замеру с трансляцией и без неё. Для каждого нужно хотя бы 15 минут.",
                     "Measure once with mirroring and once without it, for at least 15 minutes each.")
        }
        if summary.idle.count == 0 {
            return w("Осталось замерить расход без трансляции при том же энергосбережении.",
                     "Add an idle run with the same Low Power Mode setting.")
        }
        if summary.mirror.count == 0 {
            return w("Осталось замерить расход с трансляцией при том же энергосбережении.",
                     "Add a mirroring run with the same Low Power Mode setting.")
        }
        return w("Попробуйте более длинный замер. Пока индикатор не сдвинулся, разницу оценить нельзя.",
                 "Try a longer run. Both modes need a visible drop before they can be compared.")
    }

    private func bar(_ mode: Mode, _ totals: Totals, _ maximum: Double) -> some View {
        let dark = scheme == .dark
        let idle = dark ? mint : Color(red: 0.02, green: 0.43, blue: 0.37)
        let active = dark ? violet : Color(red: 0.39, green: 0.24, blue: 0.68)
        let color = mode == .idle ? idle : active
        return VStack(alignment: .leading, spacing: 8) {
            Label(mode.label(w), systemImage: mode == .idle ? "iphone" : "display")
                .font(.headline)
            if totals.count > 0 {
                Text(totals.estimate(w)).font(.title3.bold()).monospacedDigit().foregroundStyle(color)
            }
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule().fill(color.opacity(0.13))
                    if let rate = totals.rate, maximum > 0 {
                        Capsule().fill(color.gradient)
                            .frame(width: proxy.size.width * CGFloat(rate / maximum))
                    }
                }
            }
            .frame(height: 14).accessibilityHidden(true)
            Text(totals.description(w)).font(.footnote).monospacedDigit().foregroundStyle(.secondary)
            if totals.unchanged > 0 {
                Text("\(w("Из них без видимого падения", "Runs without visible drop"))  \(totals.unchanged)")
                    .font(.footnote).foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var method: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(w("Точность оценки", "Reading the estimate"), systemImage: "info.circle").font(.headline)
            Text(w("За 15 минут разница всего в один пункт меняет оценку на 4 п. п./ч. Лучше измерять дольше и повторять при одинаковой нагрузке.",
                   "A one-point change over 15 minutes shifts the estimate by 4 pp/h. Measure for longer and repeat under similar workloads."))
            Text(w("Для каждого режима суммарное падение делится на общее время. Если процент не изменился, время всё равно учитывается. Интервалы с помехами можно исключить в дневнике.",
                   "Total drop is divided by total time for each mode. Intervals without a visible drop still contribute time. Exclude interrupted runs in the journal."))
        }
        .font(.subheadline).panel()
    }
}

private enum JournalFilter { case all, idle, mirror, skipped }

struct JournalPage: View {
    let entries: [Entry]
    let w: Words
    let onDelete: (UUID) -> Void
    let onToggle: (UUID) -> Void
    @State private var deleting: Entry?
    @State private var filter = JournalFilter.all

    private var filtered: [Entry] {
        switch filter {
        case .all: return entries
        case .idle: return entries.filter { $0.mode == .idle }
        case .mirror: return entries.filter { $0.mode == .mirror }
        case .skipped: return entries.filter { !$0.eligible }
        }
    }

    var body: some View {
        let visible = filtered
        NavigationStack {
            List {
                if entries.isEmpty {
                    ContentUnavailableView {
                        Label(w("Пока нет записей", "No entries yet"), systemImage: "book.closed")
                    } description: {
                        Text(w("Завершите первый замер. Здесь появятся его результат и условия.",
                               "Finish a measurement to see its results and conditions here."))
                    }
                    .listRowBackground(Color.clear)
                } else {
                    Picker(w("Показать", "Show"), selection: $filter) {
                        Text(w("Все", "All")).tag(JournalFilter.all)
                        Text(Mode.idle.label(w)).tag(JournalFilter.idle)
                        Text(Mode.mirror.label(w)).tag(JournalFilter.mirror)
                        Text(w("Исключённые", "Excluded")).tag(JournalFilter.skipped)
                    }
                    Section {
                        if visible.isEmpty {
                            Text(w("Нет записей по этому фильтру.", "No entries match this filter."))
                        }
                        ForEach(visible) { entry in
                            DisclosureGroup {
                                detail(entry)
                            } label: {
                                row(entry)
                            }
                            .swipeActions(allowsFullSwipe: false) {
                                Button(role: .destructive) { deleting = entry } label: {
                                    Label(w("Удалить", "Delete"), systemImage: "trash")
                                }
                            }
                        }
                    } header: {
                        Text("\(w("Записей", "Entries"))  \(visible.count)")
                    } footer: {
                        Text(w("Нажмите на запись, чтобы увидеть условия. Если в процессе телефон заряжался или трансляция прервалась, исключите интервал из сравнения.",
                               "Tap an entry for its conditions. Exclude intervals if you charged the phone or mirroring stopped partway through."))
                    }
                }
            }
            .navigationTitle(w("Дневник", "Journal"))
            .alert(w("Удалить этот замер?", "Delete this run?"), isPresented: Binding(
                get: { deleting != nil }, set: { if !$0 { deleting = nil } }
            ), presenting: deleting) { entry in
                Button(w("Удалить", "Delete"), role: .destructive) { onDelete(entry.id) }
                Button(w("Отмена", "Cancel"), role: .cancel) {}
            } message: { entry in
                Text("\(entry.mode.label(w)) · \(entry.run.start.time.formatted(date: .abbreviated, time: .shortened))")
            }
        }
    }

    private func row(_ entry: Entry) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            Label(entry.mode.label(w), systemImage: entry.mode == .idle ? "iphone" : "display").font(.headline)
            Text(entry.run.start.time.formatted(date: .abbreviated, time: .shortened))
                .font(.footnote).foregroundStyle(.secondary)
            Text(entry.run.summary(w)).font(.subheadline).monospacedDigit()
            if entry.eligible {
                Text(entry.run.estimate(w)).font(.subheadline.weight(.medium))
            } else {
                Label(w("Исключён из сравнения", "Excluded from comparison"), systemImage: "minus.circle")
                    .font(.footnote.weight(.medium)).foregroundStyle(.secondary)
            }
        }.padding(.vertical, 8)
    }

    private func detail(_ entry: Entry) -> some View {
        let run = entry.run
        return VStack(alignment: .leading, spacing: 12) {
            if !entry.eligible {
                Text(entry.omitted ? w("Исключён вручную. Запись сохранена.", "Manually excluded. The entry is saved.")
                                   : run.estimate(w))
                    .font(.subheadline.weight(.semibold))
            }
            endpoint(run.start, w("Начало", "Start"))
            endpoint(run.end, w("Конец", "End"))
            if run.exclusion == nil || run.exclusion == .unchanged {
                Button(entry.omitted ? w("Вернуть в сравнение", "Include in comparison")
                                     : w("Исключить из сравнения", "Exclude from comparison")) {
                    onToggle(entry.id)
                }.frame(minHeight: 44)
            }
            Button(w("Удалить запись", "Delete entry"), role: .destructive) {
                deleting = entry
            }.frame(minHeight: 44)
        }
        .buttonStyle(.borderless)
        .padding(.vertical, 8)
    }

    private func endpoint(_ reading: Reading, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text("\(label) · \(reading.time.formatted(date: .abbreviated, time: .shortened))").font(.subheadline.bold())
            Text("\(reading.charge) · \(reading.power.label(w))")
            LabeledContent(w("Нагрев", "Thermal"), value: reading.heat.label(w))
            LabeledContent(w("Энергосбережение", "Low Power Mode"), value: reading.saver(w))
        }
        .font(.footnote)
        .accessibilityElement(children: .combine)
    }
}
