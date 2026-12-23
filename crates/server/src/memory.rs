//! How much memory is in use. Live bytes come back to where they were when nothing is lost: that is what the leak test checks.

use tikv_jemalloc_ctl::{background_thread, epoch, stats};

/// Lets the allocator give memory back while nothing happens.
pub fn tidy_in_the_background() {
    // Without it memory after a peak goes back only with the next requests. That is no reason not to start.
    let _ = background_thread::write(true);
}

/// Bytes that the program holds. `None`: this program does not use the allocator, as in some tests.
pub fn live_bytes() -> Option<u64> {
    epoch::advance().ok()?;
    stats::allocated::read().ok().and_then(|bytes| u64::try_from(bytes).ok())
}

/// Bytes of memory that the machine has given to the process.
pub fn resident_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix("VmRSS:"))?;
    line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok().map(|kilobytes| kilobytes * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_says_how_much_memory_the_program_has() {
        assert!(resident_bytes().unwrap() > 1_000_000);
    }
}
