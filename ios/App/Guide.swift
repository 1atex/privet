import SwiftUI

struct Guide: View {
    let w: Words
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                Section(w("Экран по Wi-Fi", "Screen over Wi-Fi")) {
                    Label(w("Включите режим разработчика iOS. Для первой привязки подключите разблокированный iPhone к ПК по USB и подтвердите доверие.",
                            "Enable iOS Developer Mode. For initial pairing, connect your unlocked iPhone to the PC by USB and confirm trust."),
                          systemImage: "cable.connector")
                    Text(w("На ПК выполните команду из каталога «Привета». Для подготовки образа разработчика может понадобиться интернет.",
                           "Run this command from the Privet folder on the PC. Developer image setup may require internet."))
                    Text(verbatim: #".\Start-viewer.cmd --bind-usb --mount"#)
                        .font(.system(.footnote, design: .monospaced)).textSelection(.enabled)
                    Label(w("Подключите оба устройства к одной локальной сети. Разблокируйте iPhone, откройте «Экран» и нажмите Ctrl+P. Повторное нажатие остановит показ.",
                            "Use the same local network. Unlock your iPhone, open the Screen tab and press Ctrl+P. Press it again to stop mirroring."),
                          systemImage: "wifi")
                    Label(w("Для звонков и уведомлений отдельно выполните сопряжение по Bluetooth в Windows. Разрешите показ системных уведомлений в настройках Bluetooth iPhone у этого ПК.",
                            "Pair the PC separately via Bluetooth for calls and notifications. Allow system notifications for this PC in iPhone Bluetooth settings."),
                          systemImage: "bell")
                }
                Section(w("Раскладка клавиатуры", "Keyboard layouts")) {
                    Text(w("Добавьте языки на iPhone в «Настройки → Основные → Клавиатура → Клавиатуры». Телефон выбирает символы по позициям физических клавиш.",
                           "Add languages in Settings → General → Keyboard → Keyboards. The iPhone maps physical key positions to characters."))
                    LabeledContent("Ctrl+K", value: w("Ввод с ПК", "Toggle PC input"))
                    LabeledContent("F6", value: w("Сменить язык только на iPhone", "Switch only the iPhone layout"))
                    Text(w("При включённом вводе в окне «Привета» смена языка Windows переключает iPhone на следующую клавиатуру. Если языки расходятся, нажмите F6. Лучше всего работают две раскладки в одинаковом порядке.",
                           "With PC input on and Privet focused, switching languages in Windows cycles the iPhone keyboard. Use F6 to realign them. Two matching layouts work best."))
                }
                Section(w("Честное сравнение", "Comparable readings")) {
                    Text(w("На ПК отключите «Эко» и паузу при потере фокуса на время проверки. Проведите два одинаковых интервала по 15–30 минут. Меняйте только трансляцию. Следите, чтобы экран iPhone не заблокировался, а окно на ПК оставалось видимым.",
                           "Temporarily disable Eco and pause on focus loss on the PC. Run two matching 15–30 minute intervals, changing only mirroring. Keep your iPhone unlocked and the PC window visible."))
                    Text(w("Режим выбирается вручную. Программа видит только начало и конец. Зарядка между замерами, смена времени или нагрузки исказят оценку. Нагрев отражает состояние системы, без градусов.",
                           "You select the mode. Only the endpoints are sampled. Charging in between, changing the clock or workload may skew results. Thermal state is a system category, without degrees."))
                    Text(w("В дневнике нажмите на запись, чтобы посмотреть оба замера. Если во время теста вы подключали зарядку или прерывали показ, исключите запись из сравнения. Её можно вернуть или удалить.",
                           "Tap a journal entry to see both readings. Exclude it if you charged the phone or interrupted mirroring. You can include it again or delete it."))
                    Text(w("На вкладке «Сравнение» выберите режим энергосбережения. В сводке учитывается время всех подходящих интервалов, даже если индикатор не сдвинулся. Один пункт за 15 минут меняет оценку на 4 п. п./ч.",
                           "On Compare, choose a Low Power Mode setting. All qualifying intervals contribute time, even without a visible drop. One point over 15 minutes changes the estimate by 4 pp/h."))
                    Text(w("Дневник хранится на этом iPhone. При ручном экспорте передаются только сводные показатели выбранного режима энергосбережения.",
                           "The journal stays on this iPhone. Sharing sends only totals for the selected Low Power Mode setting."))
                }
            }
            .navigationTitle(w("Как пользоваться", "Guide"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button(w("Готово", "Done")) { dismiss() } }
        }
    }
}
