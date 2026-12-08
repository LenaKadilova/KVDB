// k-путевое слияние отсортированных источников. sources упорядочены от старых к новым,
// при совпадении ключей побеждает самый новый источник.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::memtable::Entry;

type Item = (Vec<u8>, Entry);

struct HeapItem {
    key: Vec<u8>,
    entry: Entry,
    src: usize,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for HeapItem {}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

// BinaryHeap — max-куча: «больше» тот, у кого ключ меньше, а при равных ключах — источник новее
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .key
            .cmp(&self.key)
            .then_with(|| self.src.cmp(&other.src))
    }
}

pub fn merge(sources: Vec<Vec<Item>>, drop_tombstones: bool) -> Vec<Item> {
    let mut iters: Vec<_> = sources.into_iter().map(Vec::into_iter).collect();
    let mut heap = BinaryHeap::new();
    for (src, it) in iters.iter_mut().enumerate() {
        if let Some((key, entry)) = it.next() {
            heap.push(HeapItem { key, entry, src });
        }
    }

    let mut out = Vec::new();
    while let Some(top) = heap.pop() {
        if let Some((key, entry)) = iters[top.src].next() {
            heap.push(HeapItem {
                key,
                entry,
                src: top.src,
            });
        }
        // более старые версии того же ключа пропускаем
        while heap.peek().is_some_and(|h| h.key == top.key) {
            let old = heap.pop().unwrap();
            if let Some((key, entry)) = iters[old.src].next() {
                heap.push(HeapItem {
                    key,
                    entry,
                    src: old.src,
                });
            }
        }
        if drop_tombstones && top.entry == Entry::Tombstone {
            continue;
        }
        out.push((top.key, top.entry));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(k: &str, val: &str) -> Item {
        (k.as_bytes().to_vec(), Entry::Value(val.as_bytes().to_vec()))
    }

    fn t(k: &str) -> Item {
        (k.as_bytes().to_vec(), Entry::Tombstone)
    }

    #[test]
    fn newest_wins() {
        let old = vec![v("a", "1"), v("b", "1"), v("c", "1")];
        let mid = vec![v("b", "2")];
        let new = vec![v("a", "3"), v("d", "3")];
        assert_eq!(
            merge(vec![old, mid, new], false),
            vec![v("a", "3"), v("b", "2"), v("c", "1"), v("d", "3")]
        );
    }

    #[test]
    fn tombstones_kept_or_dropped() {
        let old = vec![v("a", "1"), v("b", "1")];
        let new = vec![t("a"), t("z")];
        assert_eq!(
            merge(vec![old.clone(), new.clone()], false),
            vec![t("a"), v("b", "1"), t("z")]
        );
        assert_eq!(merge(vec![old, new], true), vec![v("b", "1")]);
    }

    #[test]
    fn value_after_tombstone_survives() {
        let old = vec![t("k")];
        let new = vec![v("k", "back")];
        assert_eq!(merge(vec![old, new], true), vec![v("k", "back")]);
    }

    #[test]
    fn empty_sources() {
        assert!(merge(vec![], true).is_empty());
        assert_eq!(
            merge(vec![vec![], vec![v("a", "1")], vec![]], true),
            vec![v("a", "1")]
        );
    }
}
