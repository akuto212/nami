# Изолированный тест Jellyfin

Только для Windows x64, с явным разрешением на запуск временного сервера и тестовые записи. Требуются Rust, Windows SDK, Git for Windows, Python 3.14 и [синтетические FLAC](fixtures.md). Используется [портативная сборка Jellyfin 12.4](https://repo.jellyfin.org/files/server/windows/stable/v12.4/amd64/) для Windows. Архив и содержимое исключены из Git.

```powershell
New-Item -ItemType Directory -Force target/reference
curl.exe -fsSL --proto '=https' --proto-redir '=https' https://repo.jellyfin.org/files/server/windows/stable/v12.4/amd64/jellyfin_12.4-amd64.zip -o target/reference/jellyfin.zip
python -B -u scripts/test_jellyfin.py --temporary-server
```

SHA-256 проверяется перед распаковкой по хешу первой полученной через HTTPS сборки. Независимая подпись дистрибутива не проверялась. Скрипт создаёт временную директорию внутри target, настраивает привязку к 127.0.0.1, отключает обнаружение и удалённый доступ, проверяет слушающие порты и обращается по HTTPS с тестовым CA. Адрес внешнего сервера передать нельзя. Данные и тестовый сертификат удаляются при выходе. Не перенаправляйте секреты в журнал. Тест использует отдельный случайный device ID и Windows Credential Manager с локальным сохранением. В конце теста удаляется созданная запись.

Схема запросов взята из [OpenAPI 12.4](https://api.jellyfin.org/openapi/stable/jellyfin-openapi-12.4.json). Поведение сверено с [контроллером плейлистов](https://github.com/jellyfin/jellyfin/blob/83d0d0e7f76e23e2e085c8ff67d28b772d35967d/Jellyfin.Api/Controllers/PlaylistsController.cs), [запуском сервера](https://github.com/jellyfin/jellyfin/blob/83d0d0e7f76e23e2e085c8ff67d28b772d35967d/Jellyfin.Api/Controllers/StartupController.cs) и [настройками сети](https://github.com/jellyfin/jellyfin/blob/83d0d0e7f76e23e2e085c8ff67d28b772d35967d/MediaBrowser.Common/Net/NetworkConfiguration.cs). Вызовы администрирования изолированы в Python-стенде.
