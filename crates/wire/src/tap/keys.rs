//! The keys the tap looks at, as steps of a path. Numbers up to 100 belong to `usage`.

pub(super) use crate::usage::k::{ITERATIONS, TYPE};

pub(super) const USAGE: u8 = 101;
pub(super) const MESSAGE: u8 = 102;
pub(super) const DELTA: u8 = 103;
pub(super) const TEXT: u8 = 104;
pub(super) const PARTIAL_JSON: u8 = 105;
pub(super) const THINKING: u8 = 106;
pub(super) const SIGNATURE: u8 = 107;
pub(super) const ESTIMATED: u8 = 108;
pub(super) const STOP_REASON: u8 = 109;
pub(super) const STOP_DETAILS: u8 = 110;
pub(super) const CATEGORY: u8 = 111;
pub(super) const CONTENT_BLOCK: u8 = 112;
pub(super) const CONTENT: u8 = 113;
pub(super) const DATA: u8 = 114;
pub(super) const INPUT: u8 = 115;
pub(super) const ERROR: u8 = 116;
pub(super) const CODE: u8 = 117;
pub(super) const DETAILS: u8 = 118;
pub(super) const ERROR_CODE: u8 = 119;
pub(super) const CHOICES: u8 = 120;
pub(super) const REFUSAL: u8 = 121;
pub(super) const REASONING: u8 = 122;
pub(super) const TOOL_CALLS: u8 = 123;
pub(super) const FUNCTION: u8 = 124;
pub(super) const ARGUMENTS: u8 = 125;
pub(super) const FINISH_REASON: u8 = 126;
pub(super) const CUSTOM: u8 = 127;
pub(super) const RESPONSE: u8 = 128;
pub(super) const STATUS: u8 = 129;
pub(super) const INCOMPLETE_DETAILS: u8 = 130;
pub(super) const REASON: u8 = 131;
pub(super) const ITEM_OBJECT: u8 = 132;
pub(super) const ENCRYPTED: u8 = 133;
pub(super) const OUTPUT: u8 = 134;
pub(super) const SUMMARY: u8 = 135;
pub(super) const ID: u8 = 136;
pub(super) const MODEL: u8 = 137;
pub(super) const CREATED_AT: u8 = 138;
pub(super) const SEQUENCE: u8 = 139;
pub(super) const X_GROQ: u8 = 140;

pub(super) fn step(key: &[u8]) -> u8 {
    match key {
        b"usage" => USAGE,
        b"message" => MESSAGE,
        b"delta" => DELTA,
        b"text" => TEXT,
        b"partial_json" => PARTIAL_JSON,
        b"thinking" => THINKING,
        b"signature" => SIGNATURE,
        b"estimated_tokens" => ESTIMATED,
        b"stop_reason" => STOP_REASON,
        b"stop_details" => STOP_DETAILS,
        b"category" => CATEGORY,
        b"content_block" => CONTENT_BLOCK,
        b"content" => CONTENT,
        b"data" => DATA,
        b"input" => INPUT,
        b"error" => ERROR,
        b"code" => CODE,
        b"details" => DETAILS,
        b"error_code" => ERROR_CODE,
        b"choices" => CHOICES,
        b"refusal" => REFUSAL,
        b"reasoning_content" | b"reasoning" => REASONING,
        b"tool_calls" => TOOL_CALLS,
        b"function" => FUNCTION,
        b"arguments" => ARGUMENTS,
        b"finish_reason" => FINISH_REASON,
        b"custom" => CUSTOM,
        b"response" => RESPONSE,
        b"status" => STATUS,
        b"incomplete_details" => INCOMPLETE_DETAILS,
        b"reason" => REASON,
        b"item" => ITEM_OBJECT,
        b"encrypted_content" => ENCRYPTED,
        b"output" => OUTPUT,
        b"summary" => SUMMARY,
        b"id" => ID,
        b"model" => MODEL,
        b"created_at" => CREATED_AT,
        b"sequence_number" => SEQUENCE,
        b"x_groq" => X_GROQ,
        other => crate::usage::step(other),
    }
}
