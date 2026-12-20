# Проверка зависимостей

19 декабря 2026 г. Windows x64 MSVC, rustc и Cargo 1.94.0, edition 2024, resolver 3. Во временном workspace Cargo подобрал версии с учётом заявленных требований к Rust. Это исходная проверка этапа 0. Фактическое дерево приложения закреплено в [Cargo.lock](../Cargo.lock), результаты последующих сборок приведены в [STATUS.md](../STATUS.md).

## Проверенный набор

В таблице указаны точные версии и явно включённые features при `default-features = false`. Ссылки ведут к исходным манифестам по ревизиям из `.cargo_vcs_info.json`. Лицензии взяты из `package.license`. Для Slint выбран вариант GPL.

| Пакет и исходники | Features | Лицензия |
|---|---|---|
| [slint 1.18.1](https://github.com/slint-ui/slint/blob/372cf0ee5577c3dfec309a45e7b778ba4e81b734/api/rs/slint/Cargo.toml) | `compat-1-18`, `backend-winit`, `renderer-skia`, `accessibility`, `raw-window-handle-06` | GPL-3.0-only |
| [slint-build 1.18.1](https://github.com/slint-ui/slint/blob/372cf0ee5577c3dfec309a45e7b778ba4e81b734/api/rs/build/Cargo.toml) (build) | `compat-1-18` | GPL-3.0-only |
| [tokio 1.54.2](https://github.com/tokio-rs/tokio/blob/6eb667dfcfb290b906e40949bb2eccf27a6212fc/tokio/Cargo.toml) | `rt-multi-thread`, `sync`, `time` | MIT |
| [rusqlite 0.44.0](https://github.com/rusqlite/rusqlite/blob/2bf39cdd95c32d5eb83dd98acda531ac9acbd1b4/Cargo.toml) | `bundled`, `collation` | MIT |
| [image 0.25.10](https://github.com/image-rs/image/blob/76e57184f22772dad1138e96954e57945406b15e/Cargo.toml) | `jpeg`, `png`, `webp` | MIT OR Apache-2.0 |
| [toml 1.2.3+spec-1.1.0](https://github.com/toml-rs/toml/blob/23bd8f1290ba88362568a322c21725986a67d37e/crates/toml/Cargo.toml) | `std`, `serde`, `parse`, `display` | MIT OR Apache-2.0 |
| [tracing 0.1.45](https://github.com/tokio-rs/tracing/blob/d7c901a60ce5a4f4875c4952d14c9d32ca71a71c/tracing/Cargo.toml) | `std` | MIT |
| [tracing-subscriber 0.3.24](https://github.com/tokio-rs/tracing/blob/10f1f242e65818bf17ef9b8d3367853fc58be804/tracing-subscriber/Cargo.toml) | `fmt` | MIT |
| [keyring-core 1.1.0](https://github.com/open-source-cooperative/keyring-core/blob/7cc9023d4241217b5de010a15abfa08321d60b12/Cargo.toml), [windows-native-keyring-store 1.1.0](https://github.com/open-source-cooperative/windows-native-keyring-store/blob/65bf68219cab395e7b508f57df1aa0899d20face/Cargo.toml) (Windows) | нет | MIT OR Apache-2.0 |
| [windows 0.62.2](https://github.com/microsoft/windows-rs/blob/32c3144490c016fe496a0aed769bce60987a2e9d/crates/libs/windows/Cargo.toml) (Windows) | `Media`, `Storage_Streams`, `Win32_System_WinRT` | MIT OR Apache-2.0 |
| [raw-window-handle 0.6.2](https://github.com/rust-windowing/raw-window-handle/blob/5fda8e8420b069368e9450e70c2869e32dcdffc1/Cargo.toml) (Windows) | нет | MIT OR Apache-2.0 OR Zlib |

**Slint.** Для 1.18.1 требуется Rust 1.92, для [1.19.1](https://github.com/slint-ui/slint/blob/v1.19.1/Cargo.toml#L84) уже 1.95. Winit и Skia активируют `std`, отдельный выбор `backend-default`, Qt или трея не нужен. `accessibility` сохраняет поддержку доступности, `raw-window-handle-06` нужен для SMTC. Для адаптеров Slint Cargo выбрал [winit 0.30.13](https://github.com/rust-windowing/winit/blob/e9809ef54b18499bb4f2cac945719ecc2a61061b/Cargo.toml) (Apache-2.0), [skia-safe](https://github.com/rust-skia/rust-skia/blob/b7f043e0b1e2a850e702245de811f01df1f6b0ff/skia-safe/Cargo.toml#L19-L21) и [skia-bindings](https://github.com/rust-skia/rust-skia/blob/b7f043e0b1e2a850e702245de811f01df1f6b0ff/skia-bindings/Cargo.toml#L10-L34) 0.153.3 (MIT). [Рендерер Windows](https://github.com/slint-ui/slint/blob/372cf0ee5577c3dfec309a45e7b778ba4e81b734/internal/renderers/skia/Cargo.toml#L60-L79) запрашивает `gl` и `d3d`. У [Skia m153-0.101.2](https://github.com/rust-skia/skia/blob/61e7ca4e99062cdd0ab69445d5963fb3365778f6/LICENSE) лицензия BSD-3-Clause. Состав и лицензионные уведомления нативной сборки проверить при её подготовке.

**SQLite.** У [libsqlite3-sys 0.41.0](https://github.com/rusqlite/rusqlite/blob/2bf39cdd95c32d5eb83dd98acda531ac9acbd1b4/libsqlite3-sys/Cargo.toml) (MIT) в комплекте [SQLite 3.55.0](https://www.sqlite.org/copyright.html) (public domain). Сборка `bundled` [включает FTS5](https://github.com/rusqlite/rusqlite/blob/2bf39cdd95c32d5eb83dd98acda531ac9acbd1b4/libsqlite3-sys/build.rs#L201-L211). На этапе хранения подтвердить созданием виртуальной таблицы FTS5 в памяти и запросом `MATCH` по кириллице.

**Windows.** Для токена выбрать [явный адаптер keyring](https://docs.rs/keyring/4.2.0/keyring/) с [CredReadW, CredWriteW и CredDeleteW](https://github.com/open-source-cooperative/windows-native-keyring-store/blob/65bf68219cab395e7b508f57df1aa0899d20face/src/utils.rs). При ошибке хранилища исключить сохранение в открытом виде. Для SMTC получить HWND собственного верхнеуровневого окна через [Slint Window::window_handle](https://github.com/slint-ui/slint/blob/372cf0ee5577c3dfec309a45e7b778ba4e81b734/internal/core/api.rs#L805-L821) и проверить [GetForWindow](https://learn.microsoft.com/windows/win32/api/systemmediatransportcontrolsinterop/nf-systemmediatransportcontrolsinterop-isystemmediatransportcontrolsinterop-getforwindow). Интерфейс [ISystemMediaTransportControlsInterop](https://github.com/microsoft/windows-rs/blob/32c3144490c016fe496a0aed769bce60987a2e9d/crates/libs/windows/src/Windows/Win32/System/WinRT/mod.rs#L2167-L2178) находится в `Win32_System_WinRT`. Для обложки [SetThumbnail](https://github.com/microsoft/windows-rs/blob/32c3144490c016fe496a0aed769bce60987a2e9d/crates/libs/windows/src/Windows/Media/mod.rs#L2446-L2453) нужен `Storage_Streams`.

## Воспроизведение проверки

Файлы в `target/stack/` временные. Для повторения создать там отдельный `Cargo.toml` с `[workspace]`, `resolver = "3"`, пакетом `stack-probe` версии `0.0.0` с `edition = "2024"`, `rust-version = "1.94"` и пустым `src/lib.rs`. В манифест перенесены прямые внешние зависимости [core](../crates/core/Cargo.toml) и [desktop](../crates/desktop/Cargo.toml) с теми же features, включая блокирующий HTTP прототипа. Для `serde_json` закреплена версия 1.0.157 из основного lockfile. К ним добавлены строки таблицы с точным `=` (для TOML `=1.2.3`, суффикс спецификации присвоен публикацией).

```powershell
cargo generate-lockfile --manifest-path target/stack/Cargo.toml
cargo metadata --manifest-path target/stack/Cargo.toml --locked --offline --no-deps --format-version 1
```

Обе команды прошли. Из 591 пакета реестра в пробном lockfile 458 декларируют MSRV до 1.94.0 включительно, 133 не указали MSRV. Эти числа охватывают все платформы. При подключении каждого пакета проверить фактическое дерево features и сборку целевой платформы. На этом пробном шаге нативную Skia не скачивали.

**Референс.** [yamusic-rs 1.2.1, GPL-3.0-only](https://github.com/SpolzerMod/yamusic-rs/blob/d12d1c7d1ebe0c4cd3d1cb555e521e3bf3d9c3a6/Cargo.toml#L1-L25), ревизия `d12d1c7d1ebe0c4cd3d1cb555e521e3bf3d9c3a6`, использует Rust 1.95, Slint 1.19 и [три формата изображений в core](https://github.com/SpolzerMod/yamusic-rs/blob/d12d1c7d1ebe0c4cd3d1cb555e521e3bf3d9c3a6/crates/core/Cargo.toml#L21-L25). В пробный набор не переносились [локальные подмены i-slint-core и i-slint-compiler](https://github.com/SpolzerMod/yamusic-rs/blob/d12d1c7d1ebe0c4cd3d1cb555e521e3bf3d9c3a6/Cargo.toml#L77-L82), нестабильные features и прямая зависимость от skia-safe.

На этапе 3 подключены официальные slint и slint-build 1.18.1, Winit и Skia. Для компоновки и навигации изучены [Manet](https://tilosoftware.io/manet/) и файлы [wave, playerbar, app и widgets в yamusic-rs](https://github.com/SpolzerMod/yamusic-rs/tree/d12d1c7d1ebe0c4cd3d1cb555e521e3bf3d9c3a6/ui). Реализация собственная, декорации окна системные. Источники и лицензии шрифта и SVG указаны в [уведомлениях](../THIRD_PARTY_NOTICES.md).

Этап 5 использует [windows 0.62.2](https://crates.io/crates/windows/0.62.2) и [raw-window-handle 0.6.2](https://crates.io/crates/raw-window-handle/0.6.2) под MIT OR Apache-2.0 и MIT OR Apache-2.0 OR Zlib соответственно. Обе версии уже присутствовали в Cargo.lock. HWND Winit используется с [ISystemMediaTransportControlsInterop::GetForWindow](https://learn.microsoft.com/en-us/windows/win32/api/systemmediatransportcontrolsinterop/nf-systemmediatransportcontrolsinterop-isystemmediatransportcontrolsinterop-getforwindow). Подписка на [ButtonPressed и передача метаданных](https://learn.microsoft.com/en-us/windows/uwp/audio-video-camera/system-media-transport-controls) живут в пределах окна. В Windows передаётся уменьшенная обложка в памяти, без сетевого адреса. Media_Control для чтения собственной системной сессии используется только в тестах.
