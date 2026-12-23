use crate::Outcome;

const TEXT: &str = "\
The end-to-end tests are not here yet: they need the whole server, which is put together after its parts.

When they are, this command builds blance-server, blance, blancectl and the bot, puts their folder into BLANCE_BIN_DIR and
runs crates/e2e against them, with stand-ins for the model makers, the payment providers, Telegram and the mail server.

Until then every part is tested by itself: cargo nextest run --workspace

Nothing was tested now, so this counts as failed.";

/// Says what will be here. It fails, so that nobody takes it for tests that passed.
pub fn run() -> Outcome {
    println!("{TEXT}");
    Outcome::Found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placeholder_never_counts_as_passed() {
        assert!(matches!(run(), Outcome::Found));
    }
}
