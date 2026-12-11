// Оптимистичные транзакции (OCC) с проверкой при фиксации.
//
// Каждая фиксация (в т.ч. обычный SET/DEL вне транзакции) получает номер seq.
// Транзакция запоминает seq на момент BEGIN и множество прочитанных ключей.
// При COMMIT проверяется, не менял ли кто-то эти ключи после BEGIN;
// если менял — транзакция откатывается с ошибкой Conflict. Это даёт
// сериализуемость: результат такой же, как если бы транзакции шли по очереди.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use crate::engine::{validate_key, validate_value, Db};
use crate::error::{Error, Result};
use crate::wal::Op;

#[derive(Default)]
pub(crate) struct TxnManager {
    seq: u64,
    // start_seq -> сколько активных транзакций начались с этим seq
    active: BTreeMap<u64, usize>,
    // ключи, изменённые каждой фиксацией; хранятся, пока нужны активным транзакциям
    recent: VecDeque<(u64, Vec<Vec<u8>>)>,
}

impl TxnManager {
    fn begin(&mut self) -> u64 {
        *self.active.entry(self.seq).or_default() += 1;
        self.seq
    }

    fn end(&mut self, start: u64) {
        if let Some(n) = self.active.get_mut(&start) {
            *n -= 1;
            if *n == 0 {
                self.active.remove(&start);
            }
        }
        self.prune();
    }

    fn conflicts(&self, start: u64, reads: &HashSet<Vec<u8>>) -> Option<Vec<u8>> {
        self.recent
            .iter()
            .filter(|(seq, _)| *seq > start)
            .flat_map(|(_, keys)| keys)
            .find(|k| reads.contains(*k))
            .cloned()
    }

    // Вызывается после того, как запись уже видна в memtable.
    pub(crate) fn record(&mut self, keys: Vec<Vec<u8>>) {
        self.seq += 1;
        if !self.active.is_empty() {
            self.recent.push_back((self.seq, keys));
        }
    }

    fn prune(&mut self) {
        match self.active.keys().next() {
            Some(&oldest) => {
                while self.recent.front().is_some_and(|(seq, _)| *seq <= oldest) {
                    self.recent.pop_front();
                }
            }
            None => self.recent.clear(),
        }
    }

    pub(crate) fn active_count(&self) -> usize {
        self.active.values().sum()
    }
}

pub struct Transaction {
    start: u64,
    reads: HashSet<Vec<u8>>,
    // None — удаление
    writes: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    mgr: Arc<Mutex<TxnManager>>,
    finished: bool,
}

impl Transaction {
    pub(crate) fn begin(mgr: Arc<Mutex<TxnManager>>) -> Self {
        let start = mgr.lock().expect("txn lock poisoned").begin();
        Self {
            start,
            reads: HashSet::new(),
            writes: BTreeMap::new(),
            mgr,
            finished: false,
        }
    }

    pub fn get(&mut self, db: &Db, key: &[u8]) -> Result<Option<Vec<u8>>> {
        validate_key(key)?;
        if let Some(w) = self.writes.get(key) {
            return Ok(w.clone());
        }
        self.reads.insert(key.to_vec());
        db.get(key)
    }

    pub fn set(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        validate_key(key)?;
        validate_value(value)?;
        self.writes.insert(key.to_vec(), Some(value.to_vec()));
        Ok(())
    }

    pub fn delete(&mut self, key: &[u8]) -> Result<()> {
        validate_key(key)?;
        self.writes.insert(key.to_vec(), None);
        Ok(())
    }

    pub fn commit(mut self, db: &Db) -> Result<()> {
        let ops: Vec<Op> = std::mem::take(&mut self.writes)
            .into_iter()
            .map(|(key, v)| match v {
                Some(value) => Op::Put { key, value },
                None => Op::Delete { key },
            })
            .collect();
        let (start, reads) = (self.start, std::mem::take(&mut self.reads));
        let result = db.commit_batch(ops, |mgr| match mgr.conflicts(start, &reads) {
            Some(key) => Err(Error::Conflict(format!(
                "key {:?} was changed by another transaction",
                String::from_utf8_lossy(&key)
            ))),
            None => Ok(()),
        });
        self.finish();
        result
    }

    pub fn rollback(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if !self.finished {
            self.finished = true;
            self.mgr.lock().expect("txn lock poisoned").end(self.start);
        }
    }
}

// Брошенная транзакция (например, клиент отключился) откатывается.
impl Drop for Transaction {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(ks: &[&str]) -> HashSet<Vec<u8>> {
        ks.iter().map(|k| k.as_bytes().to_vec()).collect()
    }

    #[test]
    fn detects_change_after_start() {
        let mut m = TxnManager::default();
        let start = m.begin();
        m.record(vec![b"x".to_vec()]);
        assert_eq!(m.conflicts(start, &keys(&["x"])), Some(b"x".to_vec()));
        assert_eq!(m.conflicts(start, &keys(&["y"])), None);
    }

    #[test]
    fn ignores_changes_before_start() {
        let mut m = TxnManager::default();
        let _other = m.begin();
        m.record(vec![b"x".to_vec()]);
        let start = m.begin();
        assert_eq!(m.conflicts(start, &keys(&["x"])), None);
    }

    #[test]
    fn history_is_pruned() {
        let mut m = TxnManager::default();
        m.record(vec![b"a".to_vec()]);
        assert!(m.recent.is_empty());
        let t = m.begin();
        m.record(vec![b"b".to_vec()]);
        m.record(vec![b"c".to_vec()]);
        assert_eq!(m.recent.len(), 2);
        m.end(t);
        assert!(m.recent.is_empty());
        assert_eq!(m.active_count(), 0);
    }
}
