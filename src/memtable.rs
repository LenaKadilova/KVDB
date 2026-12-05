use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Value(Vec<u8>),
    Tombstone,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Lookup<'a> {
    Found(&'a [u8]),
    Deleted,
    NotFound,
}

#[derive(Debug, Default)]
pub struct MemTable {
    map: BTreeMap<Vec<u8>, Entry>,
    approx_size: usize,
}

const ENTRY_OVERHEAD: usize = 16;

fn entry_size(key: &[u8], entry: &Entry) -> usize {
    let value_len = match entry {
        Entry::Value(v) => v.len(),
        Entry::Tombstone => 0,
    };
    key.len() + value_len + ENTRY_OVERHEAD
}

impl MemTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) {
        self.insert(key, Entry::Value(value));
    }

    pub fn delete(&mut self, key: Vec<u8>) {
        self.insert(key, Entry::Tombstone);
    }

    fn insert(&mut self, key: Vec<u8>, entry: Entry) {
        let new_size = entry_size(&key, &entry);
        if let Some(old) = self.map.get(&key) {
            self.approx_size -= entry_size(&key, old);
        }
        self.approx_size += new_size;
        self.map.insert(key, entry);
    }

    pub fn get(&self, key: &[u8]) -> Lookup<'_> {
        match self.map.get(key) {
            Some(Entry::Value(v)) => Lookup::Found(v),
            Some(Entry::Tombstone) => Lookup::Deleted,
            None => Lookup::NotFound,
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn approx_size(&self) -> usize {
        self.approx_size
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Vec<u8>, &Entry)> {
        self.map.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_and_get() {
        let mut m = MemTable::new();
        m.put(b"a".to_vec(), b"1".to_vec());
        assert_eq!(m.get(b"a"), Lookup::Found(b"1"));
        assert_eq!(m.get(b"b"), Lookup::NotFound);
    }

    #[test]
    fn overwrite_keeps_latest() {
        let mut m = MemTable::new();
        m.put(b"k".to_vec(), b"old".to_vec());
        m.put(b"k".to_vec(), b"new".to_vec());
        assert_eq!(m.get(b"k"), Lookup::Found(b"new"));
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn delete_leaves_tombstone() {
        let mut m = MemTable::new();
        m.put(b"k".to_vec(), b"v".to_vec());
        m.delete(b"k".to_vec());
        assert_eq!(m.get(b"k"), Lookup::Deleted);
        m.delete(b"absent".to_vec());
        assert_eq!(m.get(b"absent"), Lookup::Deleted);
    }

    #[test]
    fn size_accounting() {
        let mut m = MemTable::new();
        assert_eq!(m.approx_size(), 0);
        m.put(b"key".to_vec(), vec![0; 100]);
        assert_eq!(m.approx_size(), 3 + 100 + ENTRY_OVERHEAD);
        m.put(b"key".to_vec(), vec![0; 10]);
        assert_eq!(m.approx_size(), 3 + 10 + ENTRY_OVERHEAD);
        m.delete(b"key".to_vec());
        assert_eq!(m.approx_size(), 3 + ENTRY_OVERHEAD);
    }

    #[test]
    fn iteration_is_sorted() {
        let mut m = MemTable::new();
        for k in [b"c", b"a", b"b"] {
            m.put(k.to_vec(), b"x".to_vec());
        }
        let keys: Vec<_> = m.iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(keys, vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]);
    }
}
