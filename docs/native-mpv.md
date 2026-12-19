# libmpv для аудиопрототипа на Windows x64

## Подготовка

Нужны x64 PowerShell 5.1 или 7, Rust 1.94.0 для `x86_64-pc-windows-msvc`, Visual Studio Build Tools с MSVC x64 и Windows SDK, системные `curl.exe` и `tar.exe` с поддержкой 7z. Проверено с MSVC 14.44.35207, LLVM 21.1.8 из Rust и bsdtar 3.8.9.

Запустите из корня репозитория в PowerShell со стандартным каталогом Cargo `target`.

```powershell
& .\scripts\prepare-mpv.ps1
Get-FileHash -Algorithm SHA256 -LiteralPath .\target\native\libmpv-2.dll, .\target\native\mpv.lib
cargo build --locked -p audio-spike
```

Для запуска этой DLL нужен системный x64-загрузчик Vulkan даже при выключенном видео. Если скрипт предупредил о его отсутствии, проверьте установку драйвера устройства. Не подставляйте DLL из произвольного каталога или `PATH`. Отдельные `mpv.exe`, `ffmpeg.exe`, GNU toolchain и установка libmpv в систему не нужны.

Скрипт сохраняет проверенный архив в `target/mpv/`. В [процессе публикации](https://github.com/shinchiro/mpv-winbuild-cmake/blob/75033c1e5b207aee88d0c44a5839331ba64dfb5d/.github/workflows/mpv_clang.yml) автор оставляет только 30 последних релизов. Для повторной установки после `cargo clean` сохраните локальную копию архива вне репозитория. Например, из PowerShell можно передать путь к уже сохранённому файлу.

```powershell
& .\scripts\prepare-mpv.ps1 -Archive "$HOME\Downloads\mpv-dev-x86_64-20261210-git-afd386480c.7z"
```

Контрольные суммы обязательны и для локального файла. При расхождении скрипт завершается с ошибкой и сохраняет существующие файлы. Уберите из `target/mpv/` или `target/native/` только конфликтующий файл после проверки его происхождения. Другие сборки и `latest` автоматически не подставляются. Архив, DLL и библиотека импорта остаются вне Git.

## Источник и проверка

Использована [сторонняя сборка shinchiro](https://mpv.io/installation/) для обычного x86-64, выпуск [20261210](https://github.com/shinchiro/mpv-winbuild-cmake/releases/tag/20261210), [запуск сборки](https://github.com/shinchiro/mpv-winbuild-cmake/actions/runs/48435676886). [Архив mpv-dev](https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261210/mpv-dev-x86_64-20261210-git-afd386480c.7z) сверен с полем `digest` [GitHub Releases API](https://api.github.com/repos/shinchiro/mpv-winbuild-cmake/releases/assets/858006627). У DLL нет подписи Authenticode. SHA-256 закрепляет байты скачанного выпуска, гарантий воспроизводимой сборки из исходников нет.

| Файл | Байт | SHA-256 |
|---|---:|---|
| `mpv-dev-x86_64-20261210-git-afd386480c.7z` | 32 156 873 | `9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5` |
| `libmpv-2.dll` | 123 267 584 | `0cdea144d82472c0fa7b74e6184d30cbea123d2bcad9f4f8dec9bded4fccb62a` |
| `mpv.lib` | 13 206 | `bd90e5da40135c953970f35727d683cc3e7c2f5340a01d0147dbc4422f750c6f` |

После проверки архива скрипт извлекает в отдельный временный каталог только `libmpv-2.dll`, проверяет её хеш и читает таблицу экспортов через [DUMPBIN](https://learn.microsoft.com/en-us/cpp/build/reference/dumpbin-options). Из имён `mpv_*` формируется [файл определений](https://learn.microsoft.com/en-us/cpp/build/reference/building-an-import-library-and-export-file), из него `rust-lld -flavor link /lib /machine:x64` создаёт `mpv.lib`. Упакованная в архив GNU-библиотека `libmpv.dll.a` не используется. Во время подготовки никакие файлы из архива не исполняются.

Версия mpv по ресурсу DLL — `v0.42.0-269-gafd386480`. Заголовок [client.h](https://github.com/mpv-player/mpv/blob/afd386480c27e8556e9fdef503a9ca82ab754d4f/include/mpv/client.h) и файл из архива совпали по SHA-256 (`ba4e134b75ad48ccda90c56292b04a5222b815795682bfb946300ab6edbbb12a`). Версия C API — 2.7. [libmpv2 7.0.1](https://docs.rs/crate/libmpv2/7.0.1/source/src/lib.rs) объявляет 2.2 и [проверяет старшую версию](https://docs.rs/crate/libmpv2/7.0.1/source/src/mpv.rs). Набор из 54 имён функций совпадает с [libmpv2-sys 4.0.1](https://docs.rs/crate/libmpv2-sys/4.0.1/source/pregenerated_bindings.rs). Поведение опций и свойств требует отдельных проверок по [руководству данной ревизии](https://github.com/mpv-player/mpv/tree/afd386480c27e8556e9fdef503a9ca82ab754d4f/DOCS/man).

Для повторной проверки из x64 Native Tools Command Prompt выполните

```bat
dumpbin /headers target\native\libmpv-2.dll
dumpbin /dependents target\native\libmpv-2.dll
dumpbin /exports target\native\libmpv-2.dll
dumpbin /all target\native\mpv.lib
```

Для PE и COFF ожидается `8664 (x64)`, библиотека импорта указывает на `libmpv-2.dll`. В статической таблице зависимостей есть системные Win32 DLL, API sets, UCRT и `vulkan-1.dll`. Отдельных импортов DLL FFmpeg нет. Таблица не показывает библиотеки, загружаемые кодом позднее.

## Лицензии и пределы проверки

- © 2000–2026 mpv/MPlayer/mplayer2 projects. В PE указан GPL-2.0-or-later. Это согласуется с [Copyright mpv](https://github.com/mpv-player/mpv/blob/afd386480c27e8556e9fdef503a9ca82ab754d4f/Copyright) и [рецептом сборки](https://github.com/shinchiro/mpv-winbuild-cmake/blob/75033c1e5b207aee88d0c44a5839331ba64dfb5d/packages/mpv.cmake).
- В DLL найдена строка FFmpeg `N-129782-ga08586ab6`. [Рецепт FFmpeg](https://github.com/shinchiro/mpv-winbuild-cmake/blob/75033c1e5b207aee88d0c44a5839331ba64dfb5d/packages/ffmpeg.cmake) и строка конфигурации в [отдельном архиве FFmpeg того же выпуска](https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261210/ffmpeg-x86_64-git-a08586ab6.7z) (SHA-256 `88538a10a86184e29afbeae821af0939fef3bcbd4e704c018876a3c2d24a8cee`) содержат `--enable-gpl --enable-version3`, `--enable-openssl`, без `--enable-nonfree`. Для FFmpeg это [GPL версии 3](https://github.com/FFmpeg/FFmpeg/blob/a08586ab61540afbf523538f6896af8969a22483/LICENSE.md). Полная строка конфигурации непосредственно в DLL не найдена.
- В DLL присутствует строка `OpenSSL 4.2.0-dev`. В [configure FFmpeg](https://github.com/FFmpeg/FFmpeg/blob/a08586ab61540afbf523538f6896af8969a22483/configure) для OpenSSL 3 и новее при GPL предусмотрен режим версии 3. [Лицензия OpenSSL этой ветки](https://openssl-library.org/source/license/) — Apache-2.0.

Это проверка для локального прототипа. Перед распространением по [GPLv3](../LICENSE) нужно установить состав и ревизии всех связанных компонентов, проверить их условия, сохранить тексты лицензий и уведомления, включая применимые атрибуции IJG, и обеспечить доступ к Corresponding Source с патчами и скриптами сборки. В архиве разработчика полного комплекта нет. Допуск DLL к распространению остаётся открытым.
