# PLAN — порядок реализации для Codex

Каждый этап завершать только после своих критериев; не перепрыгивать аудиогейт. Небольшие коммиты, тесты, `STATUS.md`. Не просить владельца утверждать каждую техническую мелочь, но новые функции и изменения ключевых требований согласовывать.

## 0. Аудиопрототип и окружение
- [ ] Инициализировать Git/Cargo workspace, GPL-3.0 notices, .gitignore, toolchain и lockfile. Проверить `libmpv2` совместимость с Windows x64, pinned DLL + import lib, сборку, официальный manual. Не коммитить токены/бинарники без явной политики.
- [ ] Минимальный CLI spike: аудио-only libmpv, оригинальный Jellyfin stream, volume, seek, pause, next/prefetch, события, свойства input/output. Test fixtures/test account.
- [ ] Пройти таблицу Gate 0 в AUDIO.md (Direct Play, FLAC Hi-Res, gapless, output, recovery, ресурсный baseline). Проверить shared/exclusive отдельно и согласовать unresolved policy, если нужно.
- [ ] Записать воспроизводимые команды, результаты и ограничения. Windows/device checks без доступа — NOT RUN; gate открыт. Не начинать полноценный GUI, пока критический audio gate не пройден.

## 1. Core и устойчивый playback
- [ ] AudioEngine adapter, single owner worker, app controller, queue IDs/generations, shuffle/repeat/wave history; tests с mock audio events.
- [ ] Устойчивый auto-next, reorder/prefetch, seek, network recovery, no autoplay при restore, stop/shutdown. Проверка 100 быстрых операций. Сохранять статус качества отдельно от input.
- [ ] Проверка: тесты queue/EOF/error/reorder/race; live playback на Windows, без второго независимого player state.

## 2. Jellyfin, данные и sync
- [ ] API auth/base path/device ID/token storage; typed DTO и HTTP mock tests. Только музыкальные библиотеки и scope.
- [ ] SQLite migrations/indexes/FTS, settings, cache dirs, account isolation, data persistence. Restore queue/position на паузе.
- [ ] Initial/paginated sync, safe reconcile/deletion, auto/start/manual, favorites/playlists CRUD, server playback reports.
- [ ] Lyrics Jellyfin → LRCLIB, plain/sync, cache and LRC tests; artwork bounded cache. Test server changes and transient network failures.
- [ ] Проверка: авторизация, ручное добавление/удаление на тестовом сервере, внешний like/playlist sync, отключение библиотеки, restart, 401 и partial sync; no leaked secrets.

## 3. UI foundation и волна
- [ ] Официальный Slint/Winit/Skia, Inter/Lucide notices, dark/light/system/accent tokens. UI thread bridge, responsive layout, стандартные Windows decorations.
- [ ] Login/error, nav panel (push layout), A2 wave idle/playing/restore, hover/focus like, ambient derived color, real playback controls; no fake data for release.
- [ ] Нижний плеер на остальных страницах, compact progress, format popup, volume hover, basic navigation and back; no lower player on wave. Shared state.
- [ ] Проверка: startup wave/nav closed/paused; open nav and queue without overlay; resize/DPI/focus; theme switching; actual Jellyfin playback continuous across screens.

## 4. Медиатека и действия
- [ ] Albums/artists grid/list B1+B2; C1 album; artist details; unified tracks/favorites/playlist rows; sorting.
- [ ] Grouped search and cancel stale queries; context menu with play/next/enqueue/favorite/playlist/album/artist. Playlist create/edit/delete/reorder supported API.
- [ ] D1 lyrics (seek, scroll, plain), E2 queue push panel, settings four blocks, account switch/logout.
- [ ] Проверка: все экраны в обеих темах, search Cyrillic, 10k+ items, all context actions, playlist writes, screen switch with active track, no unnecessary repeated queries.

## 5. Windows и устойчивость
- [ ] SMTC/metainfo/artwork/media keys, approved shortcuts, keyboard access, window resize/Snap/DPI, native title buttons. Optionally integrate nav button title region only if native behavior preserved.
- [ ] RU/EN strings, restore geometry, sync status, all error/empty states, min-size/overflow, reduced motion. Full process shutdown; no tray.
- [ ] Проверка: system media controls, minimized playback, relaunch at paused state, logout/account isolation, offline cached catalog, reconnect cancellation, no background process.

## 6. Оптимизация, упаковка, проверка релиза
- [ ] Run OPTIMIZATION.md baseline, fix measured bottlenecks, rerun comparable tests; no feature cuts or quality changes. Verify SQL/FTS and cache/queue bounds.
- [ ] Build release Windows x64 with redistributable DLLs, license notices, source distribution obligations, pinned versions and checksums. Portable folder/zip first; installer optional later unless requested. Test on clean Windows VM with no dev tools/MPV installed, paths with Cyrillic and spaces, no unsafe DLL search.
- [ ] End-to-end test all SPEC/DESIGN/AUDIO criteria; CI fmt/clippy/tests, Windows build, automated tests with mock server; real server/DAC manual checklist. No credentials in artifacts/logs.
- [ ] Document launch, Jellyfin setup, troubleshooting, known issues and performance report; status `READY` only if all required gates pass. No unapproved features.

## Definition of done
All approved v0.1 functionality is implemented and tested; no server transcode; real audio quality/output verified where supported and accurately reported; correct UI/panel behavior; Windows package reproducible; performance measured; known limitations disclosed; license obligations documented. Outstanding mandatory tests prevent release-ready claim.
