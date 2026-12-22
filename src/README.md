Исходный код проекта лежит в этом каталоге.

- `bin/kvdb-server.rs`, `bin/kvdb-cli.rs` — точки входа сервера и консольного клиента
- `engine.rs` — движок хранения (`Db`)
- `wal.rs`, `memtable.rs`, `sstable.rs`, `merge.rs`, `manifest.rs` — LSM-дерево
- `txn.rs` — транзакции
- `protocol.rs`, `server.rs`, `client.rs`, `cli.rs` — сеть и клиент
- `codec.rs`, `crc32.rs`, `error.rs` — вспомогательные модули

Устройство описано в [../docs/documentation.md](../docs/documentation.md).
