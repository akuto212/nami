# Изолированный тест Jellyfin

Только для Windows x64, с явным разрешением на запуск временного сервера и тестовые записи. Требуются Rust, Windows SDK, Git for Windows, Python 3.14 и [синтетические FLAC](fixtures.md). Используется [портативная сборка Jellyfin 12.4](https://repo.jellyfin.org/files/server/windows/stable/v12.4/amd64/) для Windows. Архив и содержимое исключены из Git.

```powershell
New-Item -ItemType Directory -Force target/reference
curl.exe -fsSL --proto '=https' --proto-redir '=https' https://repo.jellyfin.org/files/server/windows/stable/v12.4/amd64/jellyfin_12.4-amd64.zip -o target/reference/jellyfin.zip
python -B -u scripts/test_jellyfin.py --temporary-server
```

SHA-256 проверяется перед распаковкой по хешу первой полученной через HTTPS сборки. Независимая подпись дистрибутива не проверялась. Скрипт создаёт временную директорию внутри target, настраивает привязку к 127.0.0.1, отключает обнаружение и удалённый доступ, проверяет слушающие порты и обращается по HTTPS с тестовым CA. Адрес внешнего сервера передать нельзя. Данные и тестовый сертификат удаляются при выходе. Не перенаправляйте секреты в журнал. Тест использует отдельный случайный device ID и Windows Credential Manager с локальным сохранением. В конце теста удаляется созданная запись.

Схема запросов взята из [OpenAPI 12.4](https://api.jellyfin.org/openapi/stable/jellyfin-openapi-12.4.json). Поведение сверено с [контроллером плейлистов](https://github.com/jellyfin/jellyfin/blob/83d0d0e7f76e23e2e085c8ff67d28b772d35967d/Jellyfin.Api/Controllers/PlaylistsController.cs), [запуском сервера](https://github.com/jellyfin/jellyfin/blob/83d0d0e7f76e23e2e085c8ff67d28b772d35967d/Jellyfin.Api/Controllers/StartupController.cs) и [настройками сети](https://github.com/jellyfin/jellyfin/blob/83d0d0e7f76e23e2e085c8ff67d28b772d35967d/MediaBrowser.Common/Net/NetworkConfiguration.cs). Вызовы администрирования изолированы в Python-стенде.

## Что проверяется

Запуск через Python обязателен для двух интеграционных тестов. Обычный `cargo test --workspace` не создаёт сервер, не обращается к Credential Manager и не выполняет записи.

- `python -B scripts/test_api.py` поднимает локальный HTTPS mock с префиксом. Тест проверяет авторизацию, повтор GET при 503, отсутствие повтора POST, исключение немузической библиотеки, неполную вторую страницу, 401 и отсутствие тестовых секретов в выводе.
- `python -B scripts/test_jellyfin.py --temporary-server` запускает переносимый Jellyfin. Добавляет библиотеку, проводит тесты API и БД, включая внешние изменения прямо на сервере. Только скрипт стенда вправе запускать административное сканирование и только для собственного сервера. Проверяется состояние задачи RefreshLibrary и появление проиндексированных метаданных. На этом стенде сессия администратора скрипта и сессия Rust-клиента используют разные device ID.
- [Менеджер плейлистов 12.4](https://github.com/jellyfin/jellyfin/blob/83d0d0e7f76e23e2e085c8ff67d28b772d35967d/Emby.Server.Implementations/Playlists/PlaylistManager.cs) ставит обновление метаданных в очередь. При переименовании только что созданного плейлиста клиент ждёт до истечения одной секунды с момента его создания и сверяет прочитанное имя. Серверное изменение отправляется один раз.
- Обложка — одноцветный тестовый JPEG. Тексты — две синтетические строки LRC, проверяется приоритет Jellyfin. Для резервного источника применены [правила LRCLIB](https://lrclib.net/docs.md) для `GET /api/get`. Только название, исполнитель, альбом и длительность. Допуск две секунды, при несовпадении трека результат отбрасывается. Тесты не отправляют запросов во внешний LRCLIB.

## Окно Slint на Windows

После [подготовки зависимостей](../README.md) выполните

```powershell
cargo test --locked --release -p audio-spike --lib --no-run
python -B -u scripts/test_jellyfin.py --temporary-server --ui --scale 1.5
```

Доступны коэффициенты Slint 1, 1.25, 1.5 и 2. Системные параметры монитора не меняются. Тест открывает настоящее окно Winit/Skia дважды, воспроизводит тихий синтетический FLAC в Shared, проверяет сохранённую позицию после перезапуска, выходит из временного аккаунта. Снимки клиентской области Slint сохраняются в `target/ui-<коэффициент>`. Звук не записывается. Не вводите свои данные в тестовое окно.
