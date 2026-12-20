# kvdb

Отказоустойчивая NoSQL СУБД типа «ключ-значение» на Rust с поддержкой ACID-транзакций.

**Видеодемонстрация:** [смотреть на Google Drive](https://drive.google.com/file/d/1mzuvZaM3jLWeKdBLY9nS9zv7NY9OPs4M/view?usp=sharing)

## Возможности

- [x] Хранилище в памяти (memtable) с надгробиями для удалений
- [x] Журнал упреждающей записи (WAL) и восстановление после сбоя
- [x] LSM-дерево: SSTable на диске, сброс memtable
- [x] Компакция SSTable и MANIFEST
- [x] Собственный бинарный протокол ([описание](docs/PROTOCOL.md))
- [x] TCP-сервер с параллельными подключениями
- [x] Транзакции: `BEGIN` / `COMMIT` / `ROLLBACK`
- [x] Консольный клиент (CLI)

## Документация

- [Архитектура](docs/ARCHITECTURE.md): устройство движка, восстановление, транзакции, блокировки
- [Протокол](docs/PROTOCOL.md): формат сообщений между клиентом и сервером

## Сборка и тесты

```sh
cargo build --release
cargo test
```

Без внешних зависимостей. Требуется Linux (или WSL).

Тест `tests/crash.rs` запускает настоящий процесс сервера, убивает его через `SIGKILL`
под нагрузкой и проверяет после перезапуска, что ни одна подтверждённая запись не потеряна.
То же вручную: `./scripts/crash-demo.sh`.

## Запуск

```sh
cargo run --release --bin kvdb-server -- --addr 127.0.0.1:7878 --data ./data
```

В другом терминале:

```sh
cargo run --release --bin kvdb-cli -- --addr 127.0.0.1:7878
kvdb> SET user:1 Lena
OK
kvdb> GET user:1
"Lena"
kvdb> DEL user:1
OK
kvdb> GET user:1
(nil)
```

Команду можно передать и аргументами: `kvdb-cli GET user:1`.

## Транзакции

```
kvdb> BEGIN
OK
kvdb(tx)> GET acc:1
"100"
kvdb(tx)> SET acc:1 50
OK
kvdb(tx)> SET acc:2 50
OK
kvdb(tx)> COMMIT
OK
```

Транзакции оптимистичные: изменения копятся у клиента на сервере и при `COMMIT`
записываются в WAL одной записью. Если ключ, прочитанный транзакцией, кто-то
изменил после `BEGIN`, `COMMIT` вернёт `CONFLICT` и транзакция откатится —
её нужно повторить. Уровень изоляции — сериализуемый.

## Структура

```
src/
  lib.rs        — корень библиотеки
  bin/kvdb-server.rs — сервер
  bin/kvdb-cli.rs    — консольный клиент
  server.rs     — приём соединений, обработка запросов
  client.rs     — клиентская библиотека
  cli.rs        — разбор команд клиента
  error.rs      — тип ошибок
  codec.rs      — чтение чисел и байтов из буфера
  crc32.rs      — контрольные суммы
  wal.rs        — журнал упреждающей записи
  txn.rs        — транзакции
  manifest.rs   — список живых SSTable
  memtable.rs   — упорядоченный буфер записей в памяти
  merge.rs      — k-путевое слияние для компакции
  protocol.rs   — бинарный протокол клиент-сервер
  sstable.rs    — неизменяемые отсортированные таблицы на диске
  engine.rs     — публичный API Db: get / set / delete / write_batch
tests/
  engine_basic.rs — интеграционные тесты API
  recovery.rs     — восстановление после сбоя
  flush.rs        — сброс memtable в SSTable
  compaction.rs   — компакция и MANIFEST
  transactions.rs — транзакции и конфликты
  server.rs       — сервер и клиент по сети
  crash.rs        — kill -9 сервера под нагрузкой
scripts/
  crash-demo.sh   — демонстрация восстановления после kill -9
docs/
  ARCHITECTURE.md, PROTOCOL.md
```
