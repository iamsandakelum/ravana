//! A bucket table of the game's emptied, in the place of its
//! `empty(owner) -> table`. The table an owner keeps the address of at
//! +0xF0010 holds an array of buckets, each the address of the first node
//! of a chain or null, a count of its nodes and a free list. Bucket after
//! bucket, each chain is put on the free list's head node by node from its
//! first, so the list takes it reversed, and its bucket made null, until
//! as many nodes as the table counts have gone or the buckets end; a chain
//! always goes whole, the nodes left to go wrapping below zero as a word
//! does. Then the table counts none and the owner's word at +0xF001C takes
//! 0x3000. The game looks at each bucket in turn and writes null over
//! every one it passes; Ravana's looks at sixteen at once and writes only
//! those that held a chain, leaving the table as the game's does.

use std::arch::x86_64::{
    __m256i, _mm256_castsi256_pd, _mm256_cmpeq_epi64, _mm256_loadu_si256, _mm256_movemask_pd,
    _mm256_setzero_si256,
};

use super::{pointer, put_pointer, put_word, word};

/// Where an owner keeps the address of its table.
const TABLE_AT: usize = 0xF_0010;

/// Where an owner keeps the word emptying sets.
const MARK_AT: usize = 0xF_001C;

/// What emptying sets it to.
const MARK: u32 = 0x3000;

/// Where a table keeps the address of its buckets.
const BUCKETS_AT: usize = 0;

/// Where a table counts its buckets.
const BUCKET_COUNT_AT: usize = 8;

/// Where a table counts its nodes.
const NODES_AT: usize = 0x10;

/// Where a table keeps the address of its free list's head node.
const FREE_AT: usize = 0x28;

/// Where a node keeps the address of the next node of the free list.
const FREE_LINK_AT: usize = 0;

/// Where a node keeps the address of the next node of its chain.
const CHAIN_LINK_AT: usize = 0x20;

/// The bytes of a bucket.
const BUCKET_BYTES: usize = 8;

/// The buckets looked at at once.
const GROUP: usize = 16;

/// The free list as chains go on it, and the nodes left to go.
#[derive(Debug, Clone, Copy)]
struct Free {
    /// The address of its head node.
    head: usize,
    /// The nodes left to go, wrapping below zero.
    left: u32,
}

impl Free {
    /// Puts the chain in the bucket at `bucket` on the list, its first
    /// node first, and makes the bucket null.
    ///
    /// # Safety
    ///
    /// `bucket` is a bucket of the table, and its chain the table's nodes.
    unsafe fn take(&mut self, bucket: usize) {
        let mut node = unsafe { pointer(bucket) };
        while node != 0 {
            let next = unsafe { pointer(node + CHAIN_LINK_AT) };
            unsafe { put_pointer(node + FREE_LINK_AT, self.head) };
            self.head = node;
            self.left = self.left.wrapping_sub(1);
            node = next;
        }
        unsafe { put_pointer(bucket, 0) };
    }
}

/// The buckets of the sixteen at `at` that hold a chain, a bit each, the
/// first lowest.
///
/// # Safety
///
/// The 128 bytes at `at` can be read.
#[target_feature(enable = "avx2")]
unsafe fn held(at: usize) -> u32 {
    let mut held = 0;
    for quarter in 0..GROUP / 4 {
        let four: __m256i = unsafe {
            _mm256_loadu_si256(std::ptr::with_exposed_provenance(
                at + quarter * 4 * BUCKET_BYTES,
            ))
        };
        let empty = _mm256_cmpeq_epi64(four, _mm256_setzero_si256());
        let nulls = _mm256_movemask_pd(_mm256_castsi256_pd(empty)).cast_unsigned();
        held |= (!nulls & 0xF) << (quarter * 4);
    }
    held
}

/// Puts the chains of the `count` buckets from `first` on `free`, bucket
/// after bucket, until no nodes are left to go or the buckets end.
///
/// # Safety
///
/// `first` is the table's buckets, `count` of them, and their chains the
/// table's nodes.
#[target_feature(enable = "avx2")]
unsafe fn free_chains(first: usize, count: usize, mut free: Free) -> Free {
    let mut at = 0;
    while free.left != 0 && count - at >= GROUP {
        let mut held = unsafe { held(first + at * BUCKET_BYTES) };
        while held != 0 && free.left != 0 {
            let bucket = at + held.trailing_zeros() as usize;
            held &= held - 1;
            unsafe { free.take(first + bucket * BUCKET_BYTES) };
        }
        at += GROUP;
    }
    while free.left != 0 && at < count {
        let bucket = first + at * BUCKET_BYTES;
        if unsafe { pointer(bucket) } != 0 {
            unsafe { free.take(bucket) };
        }
        at += 1;
    }
    free
}

/// In the place of the game's `empty(owner)`: every chain of the table at
/// the owner's +0xF0010 put on its free list until its nodes are gone,
/// then the table's count made 0 and the owner's word at +0xF001C 0x3000;
/// the table's address given back, as the game's does.
///
/// # Safety
///
/// As the game's: `owner` is an owner of the game's, its table and the
/// table's nodes no other thread's while it runs.
#[target_feature(enable = "avx2")]
pub(super) unsafe extern "system" fn empty(owner: usize) -> usize {
    let table = unsafe { pointer(owner + TABLE_AT) };
    let count = unsafe { word(table + BUCKET_COUNT_AT) } as usize;
    let left = unsafe { word(table + NODES_AT) };
    if left != 0 && count != 0 {
        let first = unsafe { pointer(table + BUCKETS_AT) };
        let head = unsafe { pointer(table + FREE_AT) };
        let free = unsafe { free_chains(first, count, Free { head, left }) };
        unsafe { put_pointer(table + FREE_AT, free.head) };
    }
    unsafe { put_word(table + NODES_AT, 0) };
    unsafe { put_word(owner + MARK_AT, MARK) };
    table
}
