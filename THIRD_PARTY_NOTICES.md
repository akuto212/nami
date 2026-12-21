# Сторонние компоненты nami

Windows x64 MSVC. Для кода [nami](crates/desktop/Cargo.toml) и [nami-core](crates/core/Cargo.toml) выбрана [GPL-3.0-only](LICENSE). У сторонних компонентов сохраняются собственные условия. **Проверка комплекта для распространения EXE и DLL ещё не завершена.** В переносимой сборке относительные ссылки на документацию, исходники и ресурсы относятся к каталогу `project` в отдельном архиве исходников.

## Прямые зависимости Rust

Ссылки ведут к манифестам и лицензиям опубликованных пакетов. Версии и контрольные суммы архивов закреплены в [Cargo.lock](Cargo.lock). Для пяти пакетов с выбором между MIT и Apache-2.0 ниже приведено уведомление MIT.

| Пакет | Назначение | Лицензия по манифесту |
|---|---|---|
| [libmpv2 7.0.1](https://docs.rs/crate/libmpv2/7.0.1/source/Cargo.toml.orig) | Управление libmpv | [LGPL-2.1](https://docs.rs/crate/libmpv2/7.0.1/source/LICENSE) |
| [libmpv2-sys 4.0.1](https://docs.rs/crate/libmpv2-sys/4.0.1/source/Cargo.toml.orig) | Привязки C API | [LGPL-2.1](https://docs.rs/crate/libmpv2-sys/4.0.1/source/LICENSE) |
| [reqwest 0.12.28](https://docs.rs/crate/reqwest/0.12.28/source/Cargo.toml.orig) | HTTPS с Rustls | [MIT](https://docs.rs/crate/reqwest/0.12.28/source/LICENSE-MIT) OR [Apache-2.0](https://docs.rs/crate/reqwest/0.12.28/source/LICENSE-APACHE) |
| [serde 1.0.228](https://docs.rs/crate/serde/1.0.228/source/Cargo.toml.orig) | Десериализация | [MIT](https://docs.rs/crate/serde/1.0.228/source/LICENSE-MIT) OR [Apache-2.0](https://docs.rs/crate/serde/1.0.228/source/LICENSE-APACHE) |
| [serde_json 1.0.157](https://docs.rs/crate/serde_json/1.0.157/source/Cargo.toml.orig) | JSON Jellyfin | [MIT](https://docs.rs/crate/serde_json/1.0.157/source/LICENSE-MIT) OR [Apache-2.0](https://docs.rs/crate/serde_json/1.0.157/source/LICENSE-APACHE) |
| [sha2 0.10.9](https://docs.rs/crate/sha2/0.10.9/source/Cargo.toml.orig) | Проверка SHA-256 DLL | [MIT](https://docs.rs/crate/sha2/0.10.9/source/LICENSE-MIT) OR [Apache-2.0](https://docs.rs/crate/sha2/0.10.9/source/LICENSE-APACHE) |
| [windows-sys 0.61.2](https://docs.rs/crate/windows-sys/0.61.2/source/Cargo.toml.orig) | Загрузка DLL через Win32 | [MIT](https://docs.rs/crate/windows-sys/0.61.2/source/license-mit) OR [Apache-2.0](https://docs.rs/crate/windows-sys/0.61.2/source/license-apache-2.0) |

В манифестах обеих привязок [libmpv2-rs](https://github.com/kohsine/libmpv2-rs) автором указан kohsine. В [README](https://docs.rs/crate/libmpv2/7.0.1/source/README.md) отмечен вклад @anlumo в рендеринг и @sirno в поддержку API 2.0. Оба пакета содержат одинаковый текст LGPL v2.1. По [SPDX](https://spdx.org/licenses/LGPL-2.1.html) устаревшее обозначение `LGPL-2.1` соответствует `LGPL-2.1-only`. Для заголовков C действует отдельное уведомление ISC.

## Нативная библиотека

В nami используется [Uyanide/mpv-winbuild-audio v0.42.0-1](https://github.com/Uyanide/mpv-winbuild-audio/releases/tag/v0.42.0-1), Windows x86_64. Условия для DLL по данным автора — LGPL-2.1-or-later. Рецепт сборки опубликован под MIT. Версии, происхождение и контрольные суммы записаны в [описании сборки](docs/native-mpv.md) и [манифесте](scripts/portable-inputs.json).

В разделах `licenses/libmpv/` файла `LICENSES.txt` приведены BUILDINFO.txt с параметрами компиляции и оригинальные уведомления mpv 0.42.0, FFmpeg 9.1, libass, libplacebo, FreeType, FriBidi, HarfBuzz, zlib, GCC и MinGW-w64. Клиент использует WASAPI. Видеовывод, скрипты, плагины и Vulkan в libmpv выключены.

## Проверка состава

Проверку можно повторить из корня репозитория на Windows x64 с [закреплённой версией Rust](rust-toolchain.toml).

```powershell
cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc
cargo tree --locked -p nami --target x86_64-pc-windows-msvc -e normal,build --prefix none --no-dedupe --format '{p} [{l}]' | Sort-Object -Unique
```

В метаданных 122 внешних пакета. Вторая команда выводит имена, версии и лицензии 109 пакетов, из них 2 собственных и 107 внешних. Дерево включает инструменты сборки и процедурные макросы. Состав поставляемого бинарника проверяется отдельно.

Jellyfin Server, спецификация OpenAPI, Gelly, Feishin и yamusic-rs использовались для сверки поведения и интерфейсов. Код, схема и ассеты из них не переносились. Ревизии и лицензии указаны в [разборе Jellyfin](docs/jellyfin-references.md) и [обзоре стека](docs/stack.md).

## Перед распространением

1. Сверить фактический состав EXE и DLL, включая статически связанные библиотеки, с исходниками, версиями, патчами и параметрами сборки. Подготовить полные тексты лицензий и применимые уведомления всех включённых компонентов. В частности, проверить [состав ring](https://docs.rs/crate/ring/0.17.14/source/LICENSE), уведомления Unicode и требования [Apache-2.0, § 4](https://www.apache.org/licenses/LICENSE-2.0.html#redistribution).
2. Для Rust-привязок приложить LGPL v2.1 и уведомление об их использовании. Проверить возможность изменить привязки и заново скомпоновать приложение из предоставленных исходников по [LGPL v2.1, § 6(a)](https://spdx.org/licenses/LGPL-2.1.html). Динамически загружается сама libmpv, а Rust-привязки собираются в составе приложения.
3. Проверить включение частей IJG из FFmpeg, сохранить сведения об изменениях и при необходимости добавить в документацию [предписанную атрибуцию](https://github.com/FFmpeg/FFmpeg/blob/a08586ab61540afbf523538f6896af8969a22483/libavcodec/jfdctfst.c#L14-L21) — «this software is based in part on the work of the Independent JPEG Group».
4. При публикации бинарников в сети приложить текст [GPL v3](LICENSE) и предоставить соответствующий исходный код (Corresponding Source), включая необходимые исходники библиотек, патчи и скрипты сборки и установки. Рядом со ссылкой на бинарники указать, как получить эти исходники без доплаты по § 6(d). Проверить также полноту исходников статических зависимостей DLL и возможность перелинковки.

## Уведомления из прямых зависимостей

### MIT

Строки об авторских правах из лицензий reqwest, sha2 и windows-sys приведены в этом порядке. В `LICENSE-MIT` пакетов serde и serde_json отдельной строки об авторских правах нет. Текст разрешения и отказа от гарантий общий для пяти пакетов.

```text
Copyright (c) 2016-2025 Sean McArthur

Copyright (c) 2006-2009 Graydon Hoare
Copyright (c) 2009-2013 Mozilla Foundation
Copyright (c) 2016 Artyom Pavlov

Copyright (c) Microsoft Corporation.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

### ISC

В [заголовках libmpv2-sys](https://docs.rs/crate/libmpv2-sys/4.0.1/source/include/) первая строка относится к `client.h` и `stream_cb.h`, вторая — к `render.h` и `render_gl.h`.

```text
Copyright (C) 2017 the mpv developers
Copyright (C) 2018 the mpv developers

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```

## Этап 2

[Закреплённые версии и исходники](docs/stack.md) для Tokio 1.54.2 (MIT, Copyright (c) Tokio Contributors), rusqlite 0.44.0 (MIT, Copyright (c) 2014 The rusqlite developers), keyring-core 1.1.0 и windows-native-keyring-store 1.1.0 (MIT OR Apache-2.0). Для идентификатора устройства используется [getrandom 0.2.17](https://docs.rs/crate/getrandom/0.2.17/source/Cargo.toml) (MIT OR Apache-2.0). Встроенная SQLite поставляется через libsqlite3-sys 0.41.0. Отдельный [сервер для тестов](docs/local-jellyfin.md) не входит в поставку.
Для настроек добавлен toml 1.2.3, для JPEG, PNG и WebP — image 0.25.10. Обе зависимости под MIT OR Apache-2.0. Ссылки на их исходники указаны в [таблице стека](docs/stack.md).

## Этап 3

- [Slint и slint-build 1.18.1](docs/stack.md) используются по GPL-3.0-only. Официальные пакеты из crates.io, Winit, Skia, без локальных подмен. Точные версии транзитивных зависимостей приведены в [Cargo.lock](Cargo.lock).
- [Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1), Regular, Medium и SemiBold встроены без изменений. [SIL Open Font License 1.1 и copyright](assets/Inter-OFL.txt). Архив проверяет [prepare-ui.ps1](scripts/prepare-ui.ps1).
- [Lucide](https://github.com/lucide-icons/lucide/tree/800d7ece06c5849706e449a2de95437cdc769bf8/icons), ревизия `800d7ece06c5849706e449a2de95437cdc769bf8`. [Уведомления ISC и MIT](assets/lucide/LICENSE). Варианты play, pause, skip-back, skip-forward и heart-filled используют заливку currentColor.
- Уведомления о шрифтах и иконках включены в папку `licenses` переносимой сборки.

## Этап 5. Windows

- [windows 0.62.2](https://crates.io/crates/windows/0.62.2) · MIT OR Apache-2.0 · Copyright (c) Microsoft Corporation.
- [raw-window-handle 0.6.2](https://crates.io/crates/raw-window-handle/0.6.2) · MIT OR Apache-2.0 OR Zlib · Copyright (c) 2019 Osspial (MIT).

Для обоих пакетов применён приведённый выше текст MIT. Функциональность Media_Control входит только в тестовую сборку.

## Этап 6. Локальный комплект Windows x64

В архиве приложения все пути с префиксом `licenses/` обозначают разделы `LICENSES.txt`. У одинаковых текстов перечислены все исходные имена. В манифесте Rust пути даны относительно `licenses/`, а `../LICENSE` указывает на GPL в начале файла.

- `licenses/rust.json` содержит версии, репозитории, выражения лицензий, ссылки на тексты и SHA-256 для 352 пакетов активного дерева Cargo с зависимостями сборки. Файлы `.crate` в каталоге `registry` архива исходников сверены с Cargo.lock. Некоторые пакеты участвуют только в компиляции. Скачать дополнительные тексты и исходники можно по [закреплённым адресам](scripts/portable-inputs.json). Копия манифеста включена в раздел `licenses/portable-inputs.json`.
- Microsoft Visual C++ 2022 CRT 14.44.35112 x64, `msvcp140.dll`, `vcruntime140.dll`, `vcruntime140_1.dll`. Файлы Microsoft из `VC/Redist/MSVC/14.44.35112/x64/Microsoft.VC143.CRT` скопированы без изменений. Хеши закреплены в [упаковщике](scripts/package_windows.py). Условия поставки нужно проверить по лицензии установленного инструментария и [списку Microsoft](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution).
- В `upstream` входят рецепт mpv-winbuild-audio, девять архивов из его versions.env и исходники Skia. В `fonts` сохранён исходный архив Inter. Библиотеки Skia сверяются с бинарным архивом rust-skia. Лицензия Skia находится в `licenses/upstream`. Заголовки Vulkan нужны при компиляции libplacebo. Бинарная библиотека Vulkan в комплект не входит.

Перед публикацией сопоставить бинарные зависимости с точными исходниками, локальными патчами, скриптами, параметрами сборки и уведомлениями, включая вложенные зависимости Skia и статически связанные библиотеки [libmpv и FFmpeg](docs/native-mpv.md). Проверить доступность полного Corresponding Source по [GPLv3, раздел 6](https://www.gnu.org/licenses/gpl-3.0.html#section6). Наличие архивов основных проектов само по себе этого не подтверждает.
