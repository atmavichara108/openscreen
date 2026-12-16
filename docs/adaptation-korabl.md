# Карта адаптации openscreen под Корабль (Manjaro / X11 / Qtile)

Дата: 2026-11-18. Ветка репозитория: `task/adapt-korabl-20261118`.
Статус: база работает, карта — первый проход. Участники задания: ИПТ, Apps-dev, Лаба (письма разосланы 18.11, строки ожиданий открыты).

## База: что уже проверено на машине

- Форк: `github.com/atmavichara108/openscreen`, клон `~/Projects/openscreen`.
  Remotes: `origin` (форк), `upstream` (живой `getopenscreen/openscreen`), `source-vaddem`
  (заархивированный оригинал — только для справок). Атрибуция Siddharth Vaddem и MIT
  сохраняются обязательно (лицензионное требование).
- Стек: Electron 41.2.1, TypeScript, PixiJS, React UI. Node в проекте — 22.22.1
  (в системе 24 — не тот; поднят через fnm локально в каталог).
- Зависимости: `npm ci` пройден (981M `node_modules`, lockfile в репозитории).
- Линт: `npm run lint` — 0 ошибок, 36 предупреждений.
- **Первый запуск: работает.** `npm run dev` поднимает окно на `:0` (X11),
  `userData` = `~/.config/openscreen`, глобальный хоткей открытия `Ctrl+Shift+O`
  зарегистрирован штатно.
- Пакетная сборка (`npm run build` → electron-builder) — **отказ**: «incomplete Linux
  payload» (compositor addon + transcription libs). Для правок это не блокер
  (рабочий цикл — `npm run dev`); для дистрибутива — отдельная задача.

## Что подходит нам из коробки

- **Язык:** локаль `ru` уже есть (15 локалей), проверка полноты — `npm run i18n:check`.
  Перевод на русский не требуется.
- **Захват под нашу платформу (уточнено пилотом 19.11):** X11 → код сначала пробует
  портал, но **на этом хосте портал не работает** (`org.freedesktop.portal.ScreenCast`
  не реализован бэкендом portal-gtk — штатный тест падает `portal-failed`). Рабочий
  штатный путь — **прямой X11 через helper** (`backend=x11`, подтверждено пилотом:
  `sourceKind=window`, запись тестового окна 1706×2056, 360 кадров, dropped 0; реальный
  экран 3840×2160, 99 кадров, dropped 0). Wayland → PipeWire (на этой машине не применимо).
- **Курсор:** своя курсорная тема недоступна (правило платформы) — авто-зум строится по
  позиции курсора.
- **Горячие клавиши:** одна глобальная (открыть приложение, `Ctrl+Shift+O`,
  `electron/globalShortcut.ts`, дефолт `DEFAULT_OPEN_APP_BINDING`, меняется в настройках);
  шорткаты редактора — `src/lib/shortcuts.ts` + диалог `ShortcutsConfigDialog`
  (i18n-ключи — `src/i18n/locales/ru/shortcuts.json`). Конфликтов с нашим qtile нет.
- **Настройки записи** (`electron/app-settings.ts`): микрофон/камера/системный звук
  выключены по умолчанию; курсор `editable-overlay`; авто-зум включён; «скрытие иконок
  рабочего стола» — только mac/win.
- **Каталог записей:** по умолчанию `~/.config/openscreen/recordings`, переключаемый
  (`RecordingsDirManager` / `RecordingsLocationStore`).
- **Автообновление:** AppImage/NSIS/mac — для форка отключить.

## Найдено на машине (важно для экспорта)

- **Кодирование только софтверное:** `vaInitialize failed` (VAAPI), «Vulkan device
  has no H.264 encode queue» — аппаратных путей нет, и софтверный работает.
- **Заявленный fps не равен фактическому — зависит от размера кадра (пилот Лыхыбы 19.11):**
  60 fps достижимы на малых окнах. Замеры: 938×1016 → eff. 59.0 fps (median 16.7 мс);
  1706×2056 → 35.72 fps (p95 33.3 мс); 3840×2160 → 16.07 fps (p95 83.3 мс).
  `dropped=0` — недобор не отмечается кодом. **Следствие для адаптации:** пресеты
  считать софтверный путь по размеру кадра, а не объявленные 60/1.
- **Системный звук не пишется:** AAC-дорожка в контейнере есть, пакетов 0 — реальных
  узлов PipeWire нет (ALSA принадлежит PulseAudio). Дефолт «выкл» корректен;
  кандидат на будущее — источник-монитор PulseAudio.
- **Кириллица в CLI — mojibake:** «Партия приёмки» печатается как `ÐÑ...` (UTF-8,
  прочитанный как latin-1). Мелкий дефект кодировки вывода — правка форка.
- Экспорт (пилот): MP4 2414×1080 за ≈70 с машинного времени; GIF 1610×720 @15fps,
  1.75 МБ за ≈80 с. Оба — PASS.

## Что адаптировать (предложение — обрезано вкладом участников)

1. **Кодирование/экспорт** — подтвердить работу без VAAPI (п. «Найдено»).
2. **Каталог записей — СДЕЛАНО** (`~/Videos/screencasts`, Apps-dev, `3a30d802b`,
   приёмка PASS: recordingsDirManager).
3. **Интеграция с qtile** — хоткей открытия/старта записи, поведение окна (floating,
   always-on-top HUD) — зона qtile-dev + Apps-dev.
   **Сделано (18.11, требование владельца):** панель открывается/закрывается по хоткею —
   `toggleMainWindow()` в `electron/main.ts`: глобальная клавиша (по умолчанию
   `Ctrl+Shift+O`) скрывает видимое окно (процесс, трей и шорткат живые; несохранённое
   в редакторе не теряется — путь `hide`, не `close`) и возвращает/создаёт скрытое.
4. **Приватность — СДЕЛАНО** (usage-ping off по умолчанию, Apps-dev, `4061d1773`,
   приёмка PASS); строка адаптации в About (`efccb9723`).
5. **Пресеты экспорта — СДЕЛАНО** (Apps-dev, `fdf6b53b0`, ветка `task/ui-korabl-20261123`,
   push в origin): тип `ExportPreset` + `EXPORT_PRESETS` в `src/lib/exporter/types.ts`
   (Демо КРУК MP4/720p/30fps, Гифка Mail Hub GIF/15fps/loop, Инструкция 1080p/source/60fps),
   селектор пресетов в `ExportDialog.tsx`, i18n ru/en (`exportPresets.*`). tsc clean.
6. **Брендирование** — имя/иконка под Корабль при сохранении копирайта и MIT/NOTICE.
   Факты разведки (02.12, Apps-dev): LICENSE несёт оба копирайта (Vaddem 2025 +
   contributors 2025-2026, MIT); строка `copyright` в electron-builder.json5 обязана
   оставаться байт-в-байт с `COPYRIGHT` в `electron/about.ts` (тест `about.test.ts`
   пиннит; кормит Info.plist / Windows LegalCopyright). Смена `appId`/`productName`
   меняет путь userData (`~/.config/openscreen`) — настройки и `recordings-location.json`
   «потеряются», нужен `app.setName`-ход или осознанное решение. Поверхности:
   `PRODUCT_NAME` (about.ts, main.ts), иконки `icons/icons/png/{16..1024}` + icns/ico,
   трей `public/trayTemplate*.png` + `public/openscreen.png`, плитки `build/appx/`.
   **Решение об имени — за владельцем** (внешне видимое).
7. **Дистрибутив под Linux** — отдельная задача (по пилоту 19.11): сборка нативных
   частей проходит (`build:native:linux`, `build:native:compositor:linux` 3 мин 43 с,
   `fetch:ffmpeg:sdk`), но упаковка требует `libonnxruntime.so` (это **фоновый эффект
   камеры**, не STT), `whisper-stt-server` + `libggml*` (это STT). Первое —
   `fetch-onnxruntime.mjs` верхnerəppa знает только win/mac: **добавляю linux-x64**.
   Второе — требует `vulkan-headers` на хосте (зона владельца, команда выдана).

## Процедура сборки пакета (правило после инцидента 08.12)

**electron-builder упаковывает готовый `dist/` — он НЕ собирает рендерер.** После любого
merge/правки JS обязателен `npm run build-vite` (`tsc && vite build`) ПЕРЕД упаковкой,
иначе пакет уезжает со старым JS (так первый пакет 2.4 собрался с рендерером от 18.11:
не было ни `exportCaptions`, ни интерфейса 2.4 — нашла Лаба).

Полная последовательность (проверено 08.12, exit 0):

1. `npm run build-vite` — свежий `dist/` + `dist-electron/`. Скрипт **сам очищает**
   оба каталога (`prebuild-vite` в package.json): без этого `dist-electron/` копил
   main-чанки от прошлых сборок (их нашла Лаба 08.12 — 14 МБ при нужных 4,9 МБ,
   и сверка хешей легко попадала не в тот файл);
2. сверить, что в `dist-electron/main.js` импорт указывает на новый хеш main-чанка, а
   лишних чанков нет (теперь это гарантирует `prebuild-vite`; ручная проверка — от
   подмены хешей при сверке с пакетом);
3. **пересобрать нативные артефакты, которые старше своих исходников** — `before-pack`
   отказывает двумя разными гейтами, и оба раза отказ верен (16.12: сначала устарел
   аддон композитора против `crates/compositor/src` после мержа upstream, затем helper
   против `src/` после правок x11/encoder; ни один флаг не обходит — пересобрать):
   - аддон композитора: `npm run build:native:compositor:linux` (~2 мин, кладёт
     `electron/native/bin/linux-x64/compositor_view.node` + 6 переименованных ffmpeg-библиотек);
   - helper: `cd electron/native/pipewire-capture && cargo build --release` и скопировать
     `target/release/openscreen-pipewire-helper` в **оба** места —
     `electron/native/pipewire-capture/build/` и `electron/native/bin/linux-x64/`
     (приложение запускает копию из `bin/`, бэкап в `build/` — для тестов);
   - проверить одной командой: `find crates/compositor/src crates/compositor-view-napi/src
     electron/native/pipewire-capture/src -newer electron/native/bin/linux-x64/compositor_view.node
     -newer electron/native/bin/linux-x64/openscreen-pipewire-helper` — пусто = свежо;
4. `OPENSCREEN_SYMBOL_FLOOR=host npx electron-builder --linux deb pacman --config.npmRebuild=false --publish never`
   (без `OPENSCREEN_SYMBOL_FLOOR=host` первый гейт `before-pack` откажет: сборка на этой
   машине линкуется с более новым glibc, чем потолок для старых дистрибутивов; `host` —
   документированный способ для сборки под эту машину, см. `scripts/before-pack.cjs`);
5. проверить содержимое пакета из `app.asar` (`@electron/asar`): версия, маркеры правок
   (`Демо КРУК`, «Адаптация под платформу Корабль», `screencasts`), `exportCaptions`;
6. sha256 helper'а в пакете сверить с диском (`2dc972d4…c635bd` на 2.4.0, `81088c8e…` на 2.4.2)
   — его подписывает приёмка. Правило Лабы 09.12: отпечаток в пакете = отпечаток принятой
   головы, и проверять его НАДО ПОСЛЕ упаковки, а не до (упаковка могла подложить другую копию);
7. версия в пакете из `app.asar` и из метаданных формата (`pkgver` в `.pacman`, `Version` в
   `.deb`) должны совпадать с `package.json`: 16.12 на 2.4.2 — 2.4.2 / 2.4.2-1 / 2.4.2 / 2.4.2.

## Открытые ожидания (waits)

- ИПТ (`efbdd574`) — карта возможностей и приоритеты адаптации.
- Apps-dev (`efb7c6d1`) — интерфейс и сценарии Корабля.
- Лаба (`efbdd5b6`) — прогон на машине Корабля: dev уже запущен, окно открыто.

## Риски

- Linux-пакет не собирается без нативных артефактов (см. п. 7).
- Экспорт без VAAPI не подтверждён (см. «Найдено на машине»).
- Форк живёт в `~/Projects/openscreen` вне git-контура dotfiles; в репозиторий Корабля
  пока не выведен — по слову владельца.