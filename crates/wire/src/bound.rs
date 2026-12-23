//! How many tokens a request can have at most, and how many it probably has. Pure arithmetic over a scan.

use crate::scan::Scan;

/// The sizes of a model from the catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelSize {
    /// The longest input the model takes.
    pub context_tokens: u64,
    /// The most one image can cost.
    pub image_tokens: u64,
    /// What the maker adds when any tools are sent. What it adds for certain types of tools is [`Scan::tool_overhead`].
    pub tool_overhead: u64,
}

/// Room for the maker's own framing.
const FRAMING: u64 = 1_024;

/// The fewest output tokens worth sending a request for, without a thinking budget.
const FLOOR: u64 = 4_096;

/// Pictures and files of a body. Their base64 is not text, and what they cost has nothing to do with its length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Media {
    /// Pictures, inline and by address.
    pub images: u64,
    /// Those of them that are given by address. Anthropic's counter refuses them.
    pub images_by_address: u64,
    /// PDFs and other files that are sent inline. Only the provider can count them.
    pub files: u64,
    /// Bytes of base64 of both.
    pub base64_bytes: u64,
}

impl Media {
    pub(crate) const fn add(&mut self, more: &Self) {
        self.images += more.images;
        self.images_by_address += more.images_by_address;
        self.files += more.files;
        self.base64_bytes += more.base64_bytes;
    }
}

/// The most input tokens a body can have that is sent as it was scanned: no token is shorter than one byte.
/// `body_bytes` is the length that is sent, with the fields core adds.
///
/// A converted request has its own, [`crate::convert::Converted::input_bound`]: a conversion can leave out a picture
/// that the scan has taken off the length. Neither says anything about files: `media.files` above 0 needs the
/// provider's own count.
pub fn from_bytes(scan: &Scan, body_bytes: u64, size: &ModelSize) -> u64 {
    let added = scan.tool_overhead.saturating_add(if scan.tools > 0 { size.tool_overhead } else { 0 });
    of_body(body_bytes, &scan.media, added, size)
}

/// `added` are the tokens the maker adds for tools.
pub(crate) fn of_body(body_bytes: u64, media: &Media, added: u64, size: &ModelSize) -> u64 {
    let text = body_bytes.saturating_sub(media.base64_bytes);
    let images = media.images.saturating_mul(size.image_tokens);
    text.saturating_add(images).saturating_add(added).saturating_add(FRAMING).min(size.context_tokens)
}

/// The most input tokens after the provider has counted: 5 % more, because its count is an estimate.
pub fn from_count(count: u64, size: &ModelSize) -> u64 {
    count.saturating_add(count.div_ceil(20)).saturating_add(FRAMING).min(size.context_tokens)
}

/// The fewest output tokens the request may be cut to. A thinking budget has to fit in, with room for an answer.
pub fn floor(asked: u64, thinking_budget: Option<u64>) -> u64 {
    asked.min(thinking_budget.map_or(FLOOR, |budget| budget.saturating_add(FLOOR)))
}

/// Our own count of the input, for answers the provider never counted. An honest middle and never the bound.
pub fn own_input(scan: &Scan, size: &ModelSize) -> u64 {
    let images = scan.media.images.saturating_mul(size.image_tokens / 2);
    own_text(scan).saturating_add(images).min(size.context_tokens)
}

/// The same without pictures, for places that do not know the model's sizes.
pub(crate) const fn own_text(scan: &Scan) -> u64 {
    let text = scan.text_bytes.div_ceil(4);
    let tools = scan.tool_bytes.div_ceil(3);
    let sealed = scan.sealed_bytes.div_ceil(6);
    text.saturating_add(tools).saturating_add(sealed).saturating_add(scan.token_ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Endpoint;
    use crate::scan::scan;

    const SIZE: ModelSize = ModelSize { context_tokens: 200_000, image_tokens: 4_784, tool_overhead: 1_000 };

    #[test]
    fn bytes_without_pictures_are_the_bound() {
        let body = r#"{"model":"m","messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","data":"QUJDRA=="}},{"type":"text","text":"12345"}]}]}"#;
        let found = scan(Endpoint::Messages, body.as_bytes()).unwrap();
        let bytes = body.len() as u64;
        assert_eq!(from_bytes(&found, bytes, &SIZE), bytes - 8 + 4_784 + 1_024);
        assert_eq!(from_bytes(&found, 900_000, &SIZE), 200_000);
        assert_eq!(own_input(&found, &SIZE), 2 + 2_392);
        let tools = body.replace("\"messages\"", "\"tools\":[{}],\"messages\"");
        let found = scan(Endpoint::Messages, tools.as_bytes()).unwrap();
        assert_eq!(from_bytes(&found, bytes, &SIZE), bytes - 8 + 4_784 + 1_024 + 1_000);
        assert_eq!(own_input(&found, &SIZE), 2 + 1 + 2_392);
        let bash = body.replace("\"messages\"", "\"tools\":[{\"type\":\"bash_20250124\"}],\"messages\"");
        let found = scan(Endpoint::Messages, bash.as_bytes()).unwrap();
        assert_eq!(from_bytes(&found, bytes, &SIZE), bytes - 8 + 4_784 + 1_024 + 1_000 + 325);
    }

    #[test]
    fn counted_input_gets_a_margin() {
        assert_eq!(from_count(10_000, &SIZE), 11_524);
        assert_eq!(from_count(1, &SIZE), 1_026);
        assert_eq!(from_count(u64::MAX, &SIZE), 200_000);
    }

    #[test]
    fn floors() {
        assert_eq!(floor(100, None), 100);
        assert_eq!(floor(32_000, None), 4_096);
        assert_eq!(floor(32_000, Some(10_000)), 14_096);
        assert_eq!(floor(12_000, Some(10_000)), 12_000);
    }
}
