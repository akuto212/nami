# REFERENCES — что изучать, а что не копировать

| Источник | Использовать для | Не копировать бездумно |
|---|---|---|
| [Manet](https://tilosoftware.io/manet/) | Главный дизайн-референс: спокойный UI, типографика, минимализм | Проприетарный код, ассеты, брендинг |
| [Gelly](https://github.com/Fingel/gelly) | Rust Jellyfin API, модели, sync/reporting, shuffle | GTK/Libadwaita/GLib/GObject, Subsonic, Unix-specific code, GStreamer как основной engine |
| [Feishin](https://github.com/jeffvli/feishin) | MPV integration patterns, Jellyfin API, queue/gapless/error handling | Electron/React, лишние настройки и сервисы; не считать IPC готовым libmpv API |
| [yamusic-rs](https://github.com/SpolzerMod/yamusic-rs) | Slint/Skia, компактный плеер, системные controls, виртуализация, features и optimization | Yandex API, resampling pipeline, fork/patch Slint без необходимости, чужие темы целиком |
| Яндекс Музыка | «Моя волна» как главный плеер, отдельная нижняя панель на других страницах | Сложные рекомендации, дизайн/брендинг, лишние функции |

## Точки входа в исходниках (main, пути могут измениться)
- Gelly: [jellyfin](https://github.com/Fingel/gelly/tree/main/src/jellyfin), [reporting](https://github.com/Fingel/gelly/tree/main/src/reporting), [audio/player.rs](https://github.com/Fingel/gelly/blob/main/src/audio/player.rs), [audio/shuffle.rs](https://github.com/Fingel/gelly/blob/main/src/audio/shuffle.rs), [Cargo.toml](https://github.com/Fingel/gelly/blob/main/Cargo.toml).
- Feishin: [Jellyfin API](https://github.com/jeffvli/feishin/tree/main/src/renderer/api/jellyfin), [mpv-player-engine.tsx](https://github.com/jeffvli/feishin/blob/main/src/renderer/features/player/audio-player/engine/mpv-player-engine.tsx), [package.json](https://github.com/jeffvli/feishin/blob/main/package.json).
- yamusic-rs: [Cargo.toml](https://github.com/SpolzerMod/yamusic-rs/blob/main/Cargo.toml), [core dependencies](https://github.com/SpolzerMod/yamusic-rs/blob/main/crates/core/Cargo.toml), [playerbar](https://github.com/SpolzerMod/yamusic-rs/blob/main/ui/playerbar.slint), [app layout](https://github.com/SpolzerMod/yamusic-rs/blob/main/ui/app.slint), [widgets](https://github.com/SpolzerMod/yamusic-rs/blob/main/ui/widgets.slint), [wave](https://github.com/SpolzerMod/yamusic-rs/blob/main/ui/wave.slint). Проверить platform/window integration по реальному коду, а не только визуально.

## Технические контракты
- [Jellyfin OpenAPI](https://api.jellyfin.org/), [Jellyfin server](https://github.com/jellyfin/jellyfin) — API и версии сервера.
- [MPV manual](https://mpv.io/manual/stable/), [Windows build](https://github.com/mpv-player/mpv/blob/master/DOCS/compile-windows.md), [client.h](https://github.com/mpv-player/mpv/blob/master/include/mpv/client.h), [libmpv2](https://docs.rs/crate/libmpv2/latest) — опции, свойства, события, ABI, сборка.
- [Slint Rust](https://docs.rs/slint/latest/slint/), [Winit backend](https://docs.slint.dev/latest/docs/slint/guide/backends-and-renderers/backend_winit/), [Cargo features](https://docs.slint.dev/latest/docs/rust/slint/docs/cargo_features/) — официальный GUI, UI-thread updates.
- [SQLite FTS5](https://sqlite.org/fts5.html), [rusqlite](https://docs.rs/rusqlite/), [LRCLIB API](https://lrclib.net/docs), [Microsoft SMTC](https://learn.microsoft.com/en-us/uwp/api/windows.media.systemmediatransportcontrols), [Inter](https://github.com/rsms/inter), [Lucide](https://lucide.dev/).

## Лицензирование
Проект GPL-3.0 (согласовано). Gelly, Feishin, yamusic-rs GPL-3.0; yamusic-rs явно GPL-3.0-only. Перед заимствованием проверить LICENSE/headers на конкретном commit. Зафиксировать origin URL, commit, file, copyright/attribution, изменения и соответствующие notices в THIRD_PARTY_NOTICES. При распространении производной GPL программы выполнить требования к Corresponding Source и notices. Не использовать чужие бинарники/ассеты без проверки прав; GPL референсов не означает, что все сторонние файлы/зависимости автоматически одинаково лицензированы. Для Slint выбрать совместимый GPL вариант, проверить Inter OFL, Lucide иконки и условия MPV/FFmpeg сборки. Не выдавать это за юридическое заключение.

На этапе 0 закрепить ревизии изученных референсов и версию официальной документации. Ссылки `main` здесь служат точками входа, не замороженными исходниками. Не обновлять dependency lockfile без необходимости.
