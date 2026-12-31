# Translation glossary for Russian, Turkish and Polish (app and website)

Date: 2026-12-30. Written by the agent for [the l10n plan](../l10n-ru-tr-pl-2026-12-30.md).
Russian and Turkish were added with their app catalogs. A fluent reviewer must
still approve every term (L10N-04).

Polish style: informal imperative ("Kliknij", "Wybierz"), concise UI labels, no
gendered past-tense forms addressing the reader. Placeholders are reproduced
exactly and never given a case or suffix.

Russian style: polite "вы" (lowercase), concise UI labels, impersonal or
plural constructions instead of gendered past forms addressing the reader.
Placeholders are reproduced exactly and never given a case or suffix.

Turkish style: polite imperative ("tıklayın", "seçin"), concise UI labels.
Placeholders are reproduced exactly and never given a Turkish suffix
(including apostrophe suffixes); sentences put the placeholder in a separate
phrase instead ("Aygıt: {{name}}").

| English term | Polish | Russian | Turkish | Notes |
|---|---|---|---|---|
| route (the canvas graph) | trasa | маршрут | yol | "trasa sygnału"; "Routing" as an action: routing / маршрутизация / yönlendirme |
| tool (a card on the canvas) | narzędzie | инструмент | araç | |
| card | karta | карточка | kart | |
| canvas | płótno | холст | tuval | |
| input device | urządzenie wejściowe | устройство ввода | giriş aygıtı | tool name: "Urządzenie wejściowe" / "Устройство ввода" / "Giriş Aygıtı" |
| output device | urządzenie wyjściowe | устройство вывода | çıkış aygıtı | tool name: "Urządzenie wyjściowe" / "Устройство вывода" / "Çıkış Aygıtı" |
| virtual cable | kabel wirtualny | виртуальный кабель | sanal kablo | Cable input: "Wejście kabla" / "Вход кабеля" / "Kablo Girişi"; Cable output: "Wyjście kabla" / "Выход кабеля" / "Kablo Çıkışı" |
| endpoint | punkt końcowy | конечная точка | uç nokta | pt. Windows: "punkt końcowy urządzenia" / "конечная точка устройства" / "aygıt uç noktası" |
| mute (noun/state) | wyciszenie | без звука, заглушение | sessize alma | state "Wyciszono" / "Без звука" / "Sessize alındı"; button "Wycisz" / "Заглушить" / "Sessize al". A quiet but live signal is "cisza" / "тишина" / "sessiz", never the muted word |
| privacy mute | wyciszenie prywatności | приватное отключение звука | gizlilik sessizliği | the microphone privacy latch; never softened |
| gate | bramka szumów | гейт (шумовой гейт) | kapı (gürültü kapısı) | tool name "Bramka szumów" / "Гейт" / "Kapı" |
| limiter | limiter | лимитер | limiter | tool name "Limiter" / "Лимитер" / "Limiter" |
| compressor | kompresor | компрессор | kompresör | tool name "Kompresor" / "Компрессор" / "Kompresör" |
| gain | wzmocnienie | усиление | kazanç | tool name "Wzmocnienie" / "Усиление" / "Kazanç" |
| volume | głośność | громкость | ses düzeyi | tool name "Głośność" / "Громкость" / "Ses düzeyi" |
| bypass | pominięcie | обход | atlatma | "ominięty" / "в обходе" / "atlandı" as state; verb "omiń" / "обойти" / "atla" |
| enabled | włączone | включено | etkin | |
| disabled | wyłączone | выключено | devre dışı | |
| unsaved edits | niezapisane zmiany | несохранённые изменения | kaydedilmemiş değişiklikler | |
| session | sesja | сессия | oturum | |
| preset | preset | пресет | ön ayar | |
| recording (result) | nagranie | запись | kayıt | |
| recording (activity) | nagrywanie | запись | kayıt | |
| take | ujęcie | дубль | çekim | one recorded pass |
| plugin | wtyczka | плагин | eklenti | VST plug-in |
| permission | uprawnienie | разрешение | izin | |
| device administration | administracja urządzeniami | администрирование устройств | aygıt yönetimi | |
| mixer | mikser | микшер | mikser | tool name "Mikser" / "Микшер" / "Mikser" |
| monitor / listen | odsłuch | прослушивание | dinleme | |
| loopback | pętla zwrotna | обратная петля | geri döngü | |
| sidechain | łańcuch boczny | боковая цепь | yan zincir | |
| threshold | próg | порог | eşik | |
| duck | automatyczne ściszanie | приглушение | otomatik kısma | tool name "Automatyczne ściszanie" / "Приглушение" / "Otomatik Kısma" |
| soundboard | tablica dźwięków | звуковая панель | ses paneli | |
| arm (recorder) | uzbrój | взвести | kayda hazırla | never the word for Install |
| treble | wysokie tony | высокие частоты | tiz | Polish "sopran" is a singing voice |
| meter | wskaźnik poziomu | индикатор уровня | seviye ölçer | tool name "Wskaźnik poziomu" / "Индикатор уровня" / "Seviye Ölçer" |
| tray | zasobnik | системный трей | sistem tepsisi | Windows notification area |
| token (bearer) | token | токен | belirteç | |
| bearer token | token Bearer | токен Bearer | Bearer belirteci | |
| sample rate | częstotliwość próbkowania | частота дискретизации | örnekleme hızı | |
| clipping | przesterowanie | клиппинг | kırpılma | |
| noise gate / gate tool | bramka szumów | шумовой гейт | gürültü kapısı | |
| denoise | redukcja szumu | шумоподавление | gürültü azaltma | |
| dehum | usuwanie przydźwięku | подавление фона | uğultu giderme | |
| declick | usuwanie trzasków | удаление щелчков | tık giderme | |
| refresh | odśwież | обновить | yenile | |
| save / apply | zapisz / zastosuj | сохранить / применить | kaydet / uygula | |
| discard | odrzuć | отменить | vazgeç | |
| delete / remove | usuń | удалить / убрать | sil / kaldır | |
| back | wstecz | назад | geri | |
| done | gotowe | готово | tamam | |

## Tool names

| Tool id | Polish | Russian | Turkish |
|---|---|---|---|
| physical-input | Urządzenie wejściowe | Устройство ввода | Giriş aygıtı |
| test-signal | Sygnał testowy | Тестовый сигнал | Test Sinyali |
| audio-file | Plik audio | Аудиофайл | Ses dosyası |
| soundboard | Tablica dźwięków | Звуковая панель | Ses paneli |
| endpoint-loopback | Pętla zwrotna | Обратная петля конечной точки | Uç nokta geri döngüsü |
| virtual-render-source | Wejście kabla | Вход кабеля | Kablo girişi |
| physical-output | Urządzenie wyjściowe | Устройство вывода | Çıkış aygıtı |
| network-receive | Odbiór sieciowy | Сетевой приём | Ağ Alımı |
| network-send | Wysyłanie sieciowe | Сетевая передача | Ağ Gönderimi |
| virtual-capture-sink | Wyjście kabla | Выход кабеля | Kablo çıkışı |
| volume | Głośność | Громкость | Ses düzeyi |
| gain | Wzmocnienie | Усиление | Kazanç |
| bass-treble | Niskie i wysokie tony | Низкие и высокие частоты | Bas ve Tiz |
| dehum | Usuwanie przydźwięku | Подавление фона | Uğultu Giderme |
| declick | Usuwanie trzasków | Удаление щелчков | Tık Giderme |
| denoise | Redukcja szumu | Шумоподавление | Gürültü Azaltma |
| speech-denoise | Redukcja szumu mowy | Шумоподавление речи | Konuşma Gürültü Azaltma |
| spectral-gate | Bramka spektralna | Спектральный гейт | Spektral Kapı |
| fir-filter | Filtr FIR | FIR-фильтр | FIR Filtresi |
| time-shift | Przesunięcie w czasie | Сдвиг по времени | Zaman Kaydırma |
| mixer | Mikser | Микшер | Mikser |
| duck | Automatyczne ściszanie | Приглушение | Otomatik Kısma |
| input-switch | Przełącznik wejścia | Переключатель входа | Giriş Anahtarı |
| output-switch | Przełącznik wyjścia | Переключатель выхода | Çıkış Anahtarı |
| recorder | Nagrywarka | Рекордер | Kaydedici |
| mute | Wyciszenie | Заглушение | Sessize Al |
| meter | Wskaźnik poziomu | Индикатор уровня | Seviye Ölçer |
| parametric-eq | Zaawansowany korektor | Расширенный эквалайзер | Gelişmiş EQ |
| compressor | Kompresor | Компрессор | Kompresör |
| gate | Bramka szumów | Гейт | Kapı |
| limiter | Limiter | Лимитер | Limiter |
| delay | Synchronizacja (opóźnienie) | Синхронизация (задержка) | Senkronizasyon (gecikme) |
| graphic-eq | Graficzny korektor | Графический эквалайзер | Grafik EQ |
| pitch | Zmiana wysokości | Сдвиг высоты тона | Perde kaydırma |
| fun-voice-changer | Zabawowy zmieniacz głosu | Забавный преобразователь голоса | Eğlenceli Ses Değiştirici |

## Plurals

- Polish: `_one`, `_few`, `_many`, `_other`.
- Russian: `_one`, `_few`, `_many`, `_other`.
- Turkish: `_one`, `_other` (Turkish nouns stay singular after a number:
  "{{count}} araç").
