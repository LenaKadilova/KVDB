# kvdb

Отказоустойчивая NoSQL СУБД типа «ключ-значение» на Rust с поддержкой ACID-транзакций.

## Возможности (план)

- [x] Хранилище в памяти (memtable) с надгробиями для удалений
- [x] Журнал упреждающей записи (WAL) и восстановление после сбоя
- [x] LSM-дерево: SSTable на диске, сброс memtable
- [x] Компакция SSTable и MANIFEST
- [x] Собственный бинарный протокол ([описание](docs/PROTOCOL.md))
- [ ] TCP-сервер с параллельными подключениями
- [ ] Транзакции: `BEGIN` / `COMMIT` / `ROLLBACK`
- [ ] Консольный клиент (CLI)

## Сборка и тесты

```sh
cargo build --release
cargo test
```

Без внешних зависимостей.

## Структура

```
src/
  lib.rs        — корень библиотеки
  error.rs      — тип ошибок
  codec.rs      — чтение чисел и байтов из буфера
  crc32.rs      — контрольные суммы
  wal.rs        — журнал упреждающей записи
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
```
