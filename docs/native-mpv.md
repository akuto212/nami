# libmpv для nami на Windows x64

## Подготовка

Нужны x64 PowerShell 5.1 или 7, Rust 1.94.0 для `x86_64-pc-windows-msvc`, Visual Studio Build Tools с MSVC x64 и Windows SDK, системный `curl.exe`. Для распаковки libmpv используется `%ProgramFiles%\7-Zip\7z.exe`, при его отсутствии — системный `tar.exe` с поддержкой 7z и LZMA. На Windows Server 2022 установите 7-Zip. Проверено с MSVC 14.44.35207, LLVM 21.1.8 из Rust и bsdtar 3.8.9.

Запустите из корня репозитория в PowerShell со стандартным каталогом Cargo `target`.

```powershell
& .\scripts\prepare-mpv.ps1
Get-FileHash -Algorithm SHA256 -LiteralPath .\target\native-audio\libmpv-2.dll, .\target\native-audio\mpv.lib
cargo build --locked -p nami
```

После подготовки нужны только библиотеки Windows и комплект nami. Установка Vulkan и отдельного MPV не требуется. Для локального архива можно передать `-Archive` в prepare-mpv.ps1. Скрипт проверяет контрольные суммы и не заменяет существующие файлы с несовпадающими хешами.

## Основной вариант с 21.12.2026

[Uyanide/mpv-winbuild-audio v0.42.0-1](https://github.com/Uyanide/mpv-winbuild-audio/releases/tag/v0.42.0-1), Windows x86_64. Используются mpv 0.42.0, libmpv C API 2.6, FFmpeg 9.1 и WASAPI. Клиент проверяет точную версию API. [libmpv2 7.0.1](https://docs.rs/crate/libmpv2/7.0.1/source/src/mpv.rs) проверяет совместимость по старшей версии. Заголовки client.h и stream_cb.h в архиве DLL побайтно совпали с [исходниками mpv](https://github.com/mpv-player/mpv/tree/v0.42.0/include/mpv). Все 54 экспортируемых имени `mpv_*` сохранены.

| Файл | Байт | SHA-256 |
|---|---:|---|
| [libmpv-audio-x86_64-v0.42.0-1.7z](https://github.com/Uyanide/mpv-winbuild-audio/releases/download/v0.42.0-1/libmpv-audio-x86_64-v0.42.0-1.7z) | 4 491 299 | `1da3d28d5b4c68fdb9ad7ef5c70f151e1e78da07d3fdea50394d7cb38b30c475` |
| `libmpv-2.dll` | 15 708 832 | `acb92e6d5eeabc1d329a96095eb58e533e479dedf80c02f3553fddd3e1867055` |
| `mpv.lib` | 13 206 | `bd90e5da40135c953970f35727d683cc3e7c2f5340a01d0147dbc4422f750c6f` |

Хеш архива сверялся с [GitHub Releases API](https://api.github.com/repos/Uyanide/mpv-winbuild-audio/releases/tags/v0.42.0-1), хеш DLL — с информацией из релиза. Независимая пересборка самой DLL не проводилась.

После проверки архива скрипт извлекает в отдельный временный каталог только `libmpv-2.dll`, проверяет её хеш и читает таблицу экспортов через [DUMPBIN](https://learn.microsoft.com/en-us/cpp/build/reference/dumpbin-options). Из имён `mpv_*` формируется [файл определений](https://learn.microsoft.com/en-us/cpp/build/reference/building-an-import-library-and-export-file), из него `rust-lld -flavor link /lib /machine:x64` создаёт `mpv.lib`. Упакованная в архив GNU-библиотека `libmpv.dll.a` не используется. Во время подготовки никакие файлы из архива не исполняются.

Для повторной проверки из x64 Native Tools Command Prompt выполните

```bat
dumpbin /headers target\native-audio\libmpv-2.dll
dumpbin /dependents target\native-audio\libmpv-2.dll
dumpbin /exports target\native-audio\libmpv-2.dll
dumpbin /all target\native-audio\mpv.lib
```

В таблице импортов проверенной DLL нет `vulkan-1.dll`. Загрузчик nami открывает файл по абсолютному пути, сверяет SHA-256 и сохраняет ограничение поиска зависимостей через System32. Каталог `native-audio` поставляется рядом с EXE. В сборках Cargo используется `target/native-audio`.

## Параметры и ограничения

[Рецепт сборки](https://github.com/Uyanide/mpv-winbuild-audio/tree/4360720395665820d5b5c53e228b77e48d2c0bfb) содержит список доступных форматов. Lua, JavaScript и C-плагины исключены при компиляции. В этом случае [mpv не регистрирует load-scripts](https://github.com/mpv-player/mpv/blob/v0.42.0/options/options.c), unit-тест требует ошибку PROPERTY_NOT_FOUND именно для этого свойства. Пользовательская конфигурация MPV по-прежнему отключена. Системное управление воспроизведением в nami реализовано в Rust и не требует SMTC внутри DLL.

В архиве исходников находятся рецепт сборки и девять архивов с SHA-256 из versions.env, включая заголовки Vulkan, которые нужны для компиляции libplacebo. В составе приложения сохраняются исходные уведомления и BUILDINFO.txt. См. [условия и открытые вопросы](../THIRD_PARTY_NOTICES.md).

## Проверка аудио

После [подготовки тестовых файлов](fixtures.md) и сборки release запустите в корне проекта

```powershell
python -B scripts/test_pcm.py --https
python -B scripts/test_pcm.py --seconds 2
```

Первый тест генерирует синтетические стереосигналы по 12 с, второй по 2 с. Они не используют устройства записи и вывода звука. Для каждого файла проверяется частота, число каналов и кадров. При 100% громкости и выключенном ReplayGain выход `ao=pcm` в тестовом процессе сравнивается с оригинальными отсчётами для lossless и с декодированием внешним FFmpeg для lossy. Сравнение в float32 точно представляет исходные целые сэмплы 16 и 24 бит. Для AAC эталон ограничен длительностью контейнера без дополнения последнего кадра. Тест проводился с FFmpeg 8.1. Иные реализации декодеров с потерями могут отличаться округлением.

Ключ `--https` дополнительно проверяет те же файлы через nami-probe, локальный HTTPS, оригинальный поток Jellyfin и Range, с переходами на 10%, 50%, 90%. Для воспроизведения известного сбоя на коротких Opus и Vorbis выполнить `python -B scripts/test_pcm.py --https --seconds 2`. Эта проверка остаётся красной. Когда оставшиеся данные уже помещаются в буфер, [mpv с gapless может сообщить EOF до завершения вывода](https://github.com/mpv-player/mpv/blob/v0.42.0/player/audio.c). На обеих DLL после перехода на 90% пропадала позиция.

Не поддерживаются, в частности, AMR-NB, AMR-WB, MPEG-4 ALS и DST. Кодек следует определять по данным потока, расширения файла недостаточно. Перекодирование на стороне Jellyfin не запрашивается. Сравнение декодированных данных не проверяет физический выход ЦАП.
