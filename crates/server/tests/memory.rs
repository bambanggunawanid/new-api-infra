//! One allocator for the whole program, so that what SQLite takes is counted and goes back to the machine.
#![allow(clippy::unwrap_used, reason = "a test")]

use rusqlite::Connection;
use tikv_jemalloc_ctl::{epoch, stats};

#[global_allocator]
static MEMORY: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn live() -> usize {
    epoch::advance().unwrap();
    stats::allocated::read().unwrap()
}

#[test]
fn rule_80_6_the_memory_of_the_database_is_in_the_number_that_tells_a_leak() {
    const MUCH: usize = 32 << 20;
    let before = live();
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("CREATE TABLE t (x BLOB); INSERT INTO t VALUES (zeroblob(33554432));").unwrap();
    let with = live();
    assert!(with > before + MUCH, "{before} bytes before and {with} with 32 MB in the database");
    c.close().unwrap();
    let after = live();
    assert!(after < before + MUCH / 8, "{before} bytes before and {after} after");
}
