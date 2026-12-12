#!/usr/bin/env bash
# Демонстрация: данные переживают kill -9 сервера.
set -euo pipefail

ADDR=127.0.0.1:7878
DATA=$(mktemp -d)
cargo build --release -q
SERVER=./target/release/kvdb-server
CLI=./target/release/kvdb-cli

$SERVER --addr $ADDR --data "$DATA" 2>/dev/null &
PID=$!
sleep 0.5

echo "== пишем данные"
$CLI --addr $ADDR SET user:1 Lena
printf 'BEGIN\nSET acc:1 70\nSET acc:2 130\nCOMMIT\n' | $CLI --addr $ADDR

echo "== kill -9 $PID"
kill -9 $PID
wait $PID 2>/dev/null || true

echo "== перезапуск"
$SERVER --addr $ADDR --data "$DATA" 2>/dev/null &
PID=$!
sleep 0.5

$CLI --addr $ADDR GET user:1
$CLI --addr $ADDR GET acc:1
$CLI --addr $ADDR GET acc:2

kill $PID
rm -rf "$DATA"
