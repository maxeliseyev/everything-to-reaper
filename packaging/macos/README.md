# Установщик для macOS

Универсальный `.pkg` (Apple Silicon и Intel, macOS 11+) устанавливает два файла в
`~/Library/Application Support/REAPER/Scripts/Everything to REAPER` **только для
текущего пользователя**. Установщик не запускает скрипты и не меняет настройки
REAPER. Регистрация действия через **Actions → New action → Load ReaScript**
нужна один раз; последующие обновления устанавливаются по тому же пути. Для
portable-установки перенеси оба файла вместе в её папку `Scripts`.

## Подготовка

На Mac с Xcode или Command Line Tools:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

Для сборки без ключей и проверки содержимого:

```bash
./packaging/macos/build-pkg.sh
```

Результат в `target/macos-installer/` с суффиксом `-unsigned.pkg`. Это тестовый
пакет, а не готовый файл для раздачи.

## Подпись и нотарификация

Нужна учётная запись в **Apple Developer Program** и два сертификата с
приватными ключами в Keychain: **Developer ID Application** для бинарника и
**Developer ID Installer** для `.pkg`. Возьми точные названия сертификатов
из Keychain Access. Для `notarytool` один раз сохрани учётные данные:

```bash
xcrun notarytool store-credentials everything-to-reaper \
  --apple-id "you@example.com" --team-id "TEAMID"
```

Команда запросит специальный пароль приложения Apple (*app-specific password*).
Пароль не нужно передавать скрипту или сохранять в репозитории.

```bash
export DEVELOPER_ID_APPLICATION='Developer ID Application: Your Name (TEAMID)'
export DEVELOPER_ID_INSTALLER='Developer ID Installer: Your Name (TEAMID)'
export NOTARYTOOL_PROFILE='everything-to-reaper'
./packaging/macos/build-pkg.sh --notarize
```

Скрипт подписывает универсальный бинарник с Hardened Runtime и доверенной
меткой времени, подписывает сам пакет, отправляет его в Apple, ждёт статуса
`Accepted`, прикрепляет и проверяет нотариальный билет. Готовый файл
`target/macos-installer/Everything-to-REAPER-<version>-macOS-universal.pkg`
можно прикрепить к GitHub Release. Режим `--sign` останавливается после подписи
и создаёт `-signed.pkg` без нотарификации.

Проверить готовый пакет перед публикацией:

```bash
pkg="target/macos-installer/Everything-to-REAPER-0.1.0-macOS-universal.pkg"
pkgutil --check-signature "$pkg"
xcrun stapler validate "$pkg"
spctl -a -vv -t install "$pkg"
```
