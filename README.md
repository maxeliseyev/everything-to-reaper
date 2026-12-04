# Everything to REAPER

Одно действие в REAPER для импорта сессий **Pro Tools** (`.ptx`, `.ptf`) и проектов **Cubase / Nuendo** (`.cpr`, `.npr`). Lua открывает диалог выбора файла, а нативный Rust-бинарник делает конвертацию. Для использования не нужны терминал, Python, Rust, SWS, Pro Tools, Cubase или Nuendo.

## Установка на macOS

Открой универсальный `.pkg` (Apple Silicon / Intel, macOS 11+). Он устанавливает скрипт и конвертер в `~/Library/Application Support/REAPER/Scripts/Everything to REAPER`. Затем один раз добавь скрипт через **Actions → Show action list → New action → Load ReaScript** и при желании назначь его на тулбар.

[Как собрать, подписать и нотарифицировать установщик →](packaging/macos/README.md)

## Ручная установка в REAPER

Для Windows, Linux или REAPER с нестандартной ресурсной папкой:

1. Положи **два файла в одну папку**: `reaper/Import project to REAPER.lua` и бинарник `everything-to-reaper` (на Windows — `everything-to-reaper.exe`). Можно положить их в `Scripts/Everything to REAPER` внутри ресурсной папки REAPER: **Options → Show REAPER resource path in explorer/finder**.
2. Открой **Actions → Show action list → New action → Load ReaScript** и выбери `Import project to REAPER.lua`.
3. Запускай действие **Import Pro Tools, Cubase or Nuendo project** из списка, назначь горячую клавишу или добавь его на тулбар.

Выбери исходный файл в папке с медиа (`Audio Files` для Pro Tools, `Audio` / `Edits` для Steinberg). Действие создаст `Имя (from расширение).rpp` и текстовый отчёт рядом с ним. Если конвертация уже была, можно открыть существующий `.rpp` или создать новый с номером. При открытом проекте с работой действие использует новую вкладку. Исходник и аудио не изменяются и не копируются.

## Сборка

```bash
cargo build --release --locked
```

Бинарник будет в `target/release/`. Собери его отдельно для ОС и архитектуры пользователя. Сборка и тесты в этом репозитории проверены на macOS (Apple Silicon). Действие использует штатные API REAPER; Windows и Linux не проверялись вручную.

Терминал — только для автоматизации или диагностики:

```bash
everything-to-reaper "Song.ptx"
everything-to-reaper "Song.cpr" -o "Song.rpp" --no-overwrite
```

В терминале повторный запуск без `--no-overwrite` заменяет результат. Действие REAPER всегда запускает конвертер без перезаписи.

## Что переносится

- **Pro Tools:** активные аудиоплейлисты и стереодорожки, клипы и вложенные группы, фейды, темп и маркеры. Не переносятся MIDI, неактивные плейлисты, фейдеры, панорама и мьюты дорожек; размер принят 4/4.
- **Steinberg:** дорожки и папки, аудио и обработанные сегменты, линейная и музыкальная временная база, фейды, громкость и мьюты, MIDI, маркеры, фиксированный темп и размер. Проекты с активной темповой дорожкой не поддерживаются.
- **Оба:** плагины, маршрутизация, посылы и автоматизация не переносятся. Формы сложных фейдов приблизительные.

Парсеры перенесены из [protools2reaper](https://github.com/ninshi228/protools2reaper) и [steinberg2reaper](https://github.com/ninshi228/steinberg2reaper). Оригиналы проверялись на Pro Tools HD 10, Nuendo 4.3 и Cubase 5.1.1. Rust-версия сравнена с оригиналами на синтетических проектах; совместимость с другими версиями не гарантируется.

```bash
cargo test --locked
lua tests/reaper_action.lua  # необязательно; REAPER API подменён тестовым стендом
```

См. [заметки о переносе](PORTING.md).
