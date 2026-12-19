# OPTIMIZATION — правила и методика измерений

Качество звука и согласованные функции первичны. Оптимизируем измеряемые узкие места, не добавляем фоновую активность ради удобства разработчика. Ни одно значение RAM/CPU пока не является обещанным KPI.

## Правила
- Slint virtualized lists/grid; не генерировать по компоненту на каждый трек; пагинация, stable IDs, diff обновления, UI models по видимой области.
- Обложки запрашивать в размерах отображения/DPI, ограничивать decode concurrency, memory cache и disk cache. Не декодировать 4K для 32px thumbnails. Accent извлекать из малого изображения один раз на смену трека. Не держать полные исходники и decoded copies без необходимости.
- Начальные гипотезы (не утверждённые квоты): decoded artwork 32–64 MiB, disk artwork 256 MiB, MPV buffers по AUDIO.md, 4 одновременных image fetch/decode, sync batches 250–500. Изменять по измерениям и не жертвовать корректностью; лимиты документировать. Проверить суммарный prefetch и декодирование Hi-Res.
- CPU/GPU: события вместо polling; progress обновлять с ограниченной частотой только когда нужен экран/SMTC; lyrics вычислять по позиции; не render статичные кадры и не запускать timers на скрытых страницах. После minimize остановить декоративные UI-обновления, не аудио/обязательные reports.
- HTTP connection pooling, coalesce одинаковых запросов, bounded backoff, отменять ненужные загрузки, sync не дублировать. DB индексы/FTS и batched transactions, не держать весь каталог в RAM. Запись настроек/позиции только при изменениях и checkpoint ~30 sec, без persistent audio cache.
- Cargo: только нужные features, `cargo tree -e features` и проверка дублирующих зависимостей, не копировать vendor patches yamusic-rs. Release LTO/strip оценивать сравнением; panic=abort не включать автоматически если ухудшает recovery/диагностику. Раздельно оценить размер бинарника, native DLL и runtime memory. Debug не сравнивать с release.
- Ограниченные очереди задач, отмена по поколению, без накопления старых snapshots/событий. Логирование bounded/rotated, без secrets. Никакой телеметрии.

## Бенчмарк
Сравнить release клиента, Feishin (MPV) и yamusic-rs на одной Windows машине. yamusic-rs работает с иным сервисом/движком, поэтому сравнение ориентировочное, не доказательство превосходства. Один и тот же Jellyfin/FLAC для Feishin и клиента; указать app versions, Windows build, CPU/GPU/RAM, DAC, sample rate, theme/DPI/размер окна, настройки, сеть, cache state, измерительные инструменты. Считать все процессы приложения (Electron children, MPV), не только главный. Использовать working set и private bytes отдельно, CPU average/peak, GPU engine utilization, I/O bytes; одинаковые интервалы. 3+ прогона, median и разброс. Не сравнивать чужую цифру 40 MB с измерением другой метрики.

| Сценарий | Измерения |
|---|---|
| Cold start (отдельно первый sync и обычный cold launch) | time to first responsive window, time to usable library, peak RAM/CPU |
| Warm start | same, local cache |
| Idle на волне без звука (60s) | CPU/GPU/RAM/disk/network |
| FLAC 16/44.1 и 24/96, открытое окно (5 min) | CPU/GPU/private bytes/working set, buffering, I/O |
| FLAC со свёрнутым окном (5 min) | same; не должно быть непрерывного UI rendering |
| Library 10k+ треков, scroll/search | frame time/stutter, query latency, memory growth |
| 100 смен треков и 30 min воспроизведения | memory plateau, handles, cache bounds, recoveries |
| Sync и поиск во время playback | звук не прерывается, UI responsive, write/network volume |
| Полный shutdown | процесс завершён, никаких детей/лишних handles |

Записать raw results, методику, findings и до/после оптимизации в отдельном отчёте/STATUS. Не вводить искусственный hard cap 50 MB. Regression budget определить по первой воспроизводимой baseline; не менять качество звука ради числа. При недоступном тесте обозначить как NOT RUN и точные инструкции.
