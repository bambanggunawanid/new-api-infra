/// The keys of a `usage` object. The tap uses the same numbers and adds its own above 100.
pub(crate) mod k {
    pub const TYPE: u8 = 1;
    pub const ITERATIONS: u8 = 2;
    pub const INPUT_TOKENS: u8 = 3;
    pub const OUTPUT_TOKENS: u8 = 4;
    pub const PROMPT_TOKENS: u8 = 5;
    pub const COMPLETION_TOKENS: u8 = 6;
    pub const TOTAL_TOKENS: u8 = 7;
    pub const CACHE_READ: u8 = 8;
    pub const CACHED_TOKENS: u8 = 9;
    pub const CACHE_HIT: u8 = 10;
    pub const INPUT_DETAILS: u8 = 11;
    pub const CACHE_CREATION_TOKENS: u8 = 12;
    pub const CACHE_WRITE: u8 = 13;
    pub const CACHE_CREATION: u8 = 14;
    pub const HOUR: u8 = 15;
    pub const WRITE_DETAILS: u8 = 16;
    pub const HOURS_12: u8 = 17;
    pub const OUTPUT_DETAILS: u8 = 18;
    pub const THINKING_TOKENS: u8 = 19;
}

pub(crate) fn step(key: &[u8]) -> u8 {
    match key {
        b"type" => k::TYPE,
        b"iterations" => k::ITERATIONS,
        b"input_tokens" => k::INPUT_TOKENS,
        b"output_tokens" => k::OUTPUT_TOKENS,
        b"prompt_tokens" => k::PROMPT_TOKENS,
        b"completion_tokens" => k::COMPLETION_TOKENS,
        b"total_tokens" => k::TOTAL_TOKENS,
        b"cache_read_input_tokens" => k::CACHE_READ,
        b"cached_tokens" => k::CACHED_TOKENS,
        b"prompt_cache_hit_tokens" => k::CACHE_HIT,
        b"input_tokens_details" | b"prompt_tokens_details" => k::INPUT_DETAILS,
        b"cache_creation_input_tokens" => k::CACHE_CREATION_TOKENS,
        b"cache_write_tokens" => k::CACHE_WRITE,
        b"cache_creation" => k::CACHE_CREATION,
        b"ephemeral_1h_input_tokens" => k::HOUR,
        b"cache_write_tokens_details" => k::WRITE_DETAILS,
        b"ttl_12h_tokens" => k::HOURS_12,
        b"output_tokens_details" | b"completion_tokens_details" => k::OUTPUT_DETAILS,
        b"thinking_tokens" | b"reasoning_tokens" => k::THINKING_TOKENS,
        _ => crate::json::push::OTHER,
    }
}
