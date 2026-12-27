# Границы удалённого управления iPhone на Windows

Проверка 27 декабря 2026 года. Целевая конфигурация проекта — iPhone 17 Pro с iOS 27.3 и ПК Windows в одной домашней сети.

## Локальная блокировка

В [Apple Platform Security](https://support.apple.com/guide/security/sec6ab47ebfc/web) раздел *iPhone Mirroring security* описывает две разные операции. При настройке iPhone привязывает удостоверение Mac для пересылки уведомлений. Для интерактивного доступа Mac выполняет Remote Unlock. Политику запроса подтверждения при каждом входе или автоматического входа применяет Secure Enclave на Mac. После авторизации доверенный Mac через локальное беспроводное соединение получает на время сеанса доступ к ключам защищённых данных iPhone. Физический интерфейс телефона остаётся заблокированным. Доступ прекращается при обычной разблокировке телефона.

В [условиях Apple](https://support.apple.com/en-us/120421) указаны Apple silicon или T2, macOS 15 и новее, общий Apple Account с двухфакторной аутентификацией, близость, Bluetooth и Wi-Fi. Поддерживается даже режим StandBy. Локальная блокировка сама по себе не гарантирует нулевого свечения физической панели.

Сеанс «Привет» создаётся с помощью [доверенной пары для служб разработки](https://support.apple.com/guide/security/secadb5b6434/web). Служба дисплея передаёт изображение выбранной панели. Виртуальная клавиатура и касания действуют внутри открытого сеанса дисплея. Идентификатор модели Mac в описании возможностей видеодекодера относится к согласованию медиа. Он не предоставляет полномочий Mac для Remote Unlock.

Публичного способа зарегистрировать Windows как такой Mac через CoreDevice, Windows Hello или TPM не найдено. [Требования к адаптации приложений под iPhone Mirroring](https://developer.apple.com/documentation/technotes/tn3210-optimizing-your-app-for-iphone-mirroring) относятся к приложениям внутри удалённой сессии. [Accessory Notifications](https://developer.apple.com/documentation/accessorynotifications) касается уведомлений. Ни один из этих интерфейсов не даёт Windows роль инициатора Remote Unlock.

## Почему есть звук приложений и отдельный канал звонков

| Задача | Реализация |
|---|---|
| Слышать ролик с телефона на ПК | CoreDeviceSystemAudio, выход audioSystemOutput, AAC-ELD по Wi-Fi, Ctrl+M |
| Ответить на сотовый вызов и говорить через ПК | Bluetooth Hands-Free Profile, телефонная линия Windows, Ctrl+3 |
| Перенести обычный сотовый разговор на Mac | [Apple Cellular Call Relay](https://support.apple.com/guide/security/sec28a79bf17/web) использует APNs для сигнализации и локальное защищённое соединение между устройствами для речи |
| Позвонить по Wi-Fi при слабой сотовой связи | [Wi-Fi Calling](https://support.apple.com/en-us/108066) требует поддержки оператора. Само включение опции не регистрирует ПК как гарнитуру |
| Двусторонний разговор через собственный клиент по Wi-Fi | Для собственного VoIP-вызова приложение управляет аудио обеих сторон. Нужен отдельный поставщик телефонии или собственный сервис |

По [ответу инженера Apple](https://developer.apple.com/forums/thread/841340), CallKit не предоставляет стороннему приложению двусторонний аудиопоток чужого звонка. [Добавление речи в звонок](https://developer.apple.com/documentation/avfaudio/adding-synthesized-speech-to-calls) с разрешения пользователя не даёт обратного канала. В «Привете» микрофон и динамики для сотового вызова обслуживает Windows через HFP. Состояние маршрута устанавливается по фактическому [PhoneCall.AudioDevice](https://learn.microsoft.com/en-us/uwp/api/windows.applicationmodel.calls.phonecall.audiodevice). Реальный разговор на этом ПК ещё не проверен.
