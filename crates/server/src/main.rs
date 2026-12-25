//! The server program. Everything is in the library, so that tests can use its parts.

/// It returns memory after a peak better than the others, and it can say how many bytes are alive (80-server.md 6).
#[global_allocator]
static MEMORY: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() -> std::process::ExitCode {
    blance_server::commands::main()
}
