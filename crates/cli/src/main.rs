//! The command line program `blance`.

use std::process::ExitCode;

use blance_cli::World;

fn main() -> ExitCode {
    // The shell asks for the next word: answered without anything else.
    if blance_cli::answer_the_shell() {
        return ExitCode::SUCCESS;
    }
    // One thread is enough for one person, and it starts faster.
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Error: The program could not be started: {error}.");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(blance_cli::run(std::env::args_os().collect(), World::real()));
    // A question to the keychain may still wait for a password that nobody will type any more.
    runtime.shutdown_background();
    ExitCode::from(code)
}
