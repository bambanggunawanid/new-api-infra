use bytes::Bytes;

const REMOVED: &[u8] = b"[removed]";

/// Takes ids of the owner's accounts and anything like a key out of a provider's error body, and puts our request id
/// in the place of the provider's. Every other byte stays, because clients read the wording.
pub fn clean_body(body: &[u8], request_id: &str) -> Bytes {
    let mut out = Vec::with_capacity(body.len());
    let mut pos = 0;
    while let Some(&byte) = body.get(pos) {
        let rest = body.get(pos..).unwrap_or_default();
        if word_starts(body, pos)
            && let Some((len, place)) = secret(rest)
        {
            out.extend_from_slice(match place {
                Place::Removed => REMOVED,
                Place::RequestId => request_id.as_bytes(),
            });
            pos += len;
            continue;
        }
        out.push(byte);
        pos += 1;
    }
    out.into()
}

enum Place {
    Removed,
    RequestId,
}

/// Whether a word may begin here. The body is JSON as it was sent, so the `n` of an escaped line break stands directly
/// before the next word and does not belong to it.
fn word_starts(body: &[u8], pos: usize) -> bool {
    let before = body.get(..pos).unwrap_or_default();
    match before {
        [.., b'\\', b'b' | b'f' | b'n' | b'r' | b't'] | [.., b'\\', b'u', _, _, _, _] => true,
        [.., last] => !is_word(*last),
        [] => true,
    }
}

const fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

/// The length of the id or key `text` starts with.
fn secret(text: &[u8]) -> Option<(usize, Place)> {
    // Prefix, and how many characters have to follow before it is an id and not a plain word like "user-defined".
    const IDS: [(&[u8], usize); 12] = [
        (b"org-", 8),
        (b"org_", 8),
        (b"proj_", 4),
        (b"wrkspc_", 4),
        (b"uprof_", 4),
        (b"user-", 8),
        (b"sk-blc-", 4),
        (b"blc_at_", 4),
        (b"blc_pt_", 4),
        (b"sk-ant-", 4),
        (b"sk-", 16),
        (b"req_", 8),
    ];
    let (prefix, least) = IDS.into_iter().find(|(prefix, _)| text.starts_with(prefix))?;
    let tail = text.get(prefix.len()..)?;
    let len = tail.iter().take_while(|b| is_word(**b)).count();
    let id = tail.get(..len)?;
    if len < least || (matches!(prefix, b"user-" | b"org-" | b"org_") && !looks_random(id)) {
        return None;
    }
    let place = if prefix == b"req_" { Place::RequestId } else { Place::Removed };
    Some((prefix.len() + len, place))
}

/// "org-specific" and "user-defined" are words. An id has a digit or a capital letter, or is one long run of letters.
fn looks_random(id: &[u8]) -> bool {
    id.iter().any(|b| b.is_ascii_digit() || b.is_ascii_uppercase()) || (id.len() >= 16 && !id.contains(&b'-'))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn clean(text: &str) -> String {
        String::from_utf8(clean_body(text.as_bytes(), "req_ours").to_vec()).unwrap()
    }

    #[test]
    fn ids_of_the_owner_disappear() {
        for (from, to) in [
            ("in organization org-AbCd1234EfGh5678 on", "in organization [removed] on"),
            ("org_01AbCdEf2345 x", "[removed] x"),
            ("(proj_abc123)", "([removed])"),
            ("wrkspc_01JwQvzr7rXLA5AGx3HKfFUJ", "[removed]"),
            ("uprof_011CZkZ and user-AbCdEfGh12", "[removed] and [removed]"),
            ("key sk-blc-0000aaaa1111, blc_at_12345678", "key [removed], [removed]"),
            ("sk-proj-aaaaaaaaaaaaaaaaaaaaaa", "[removed]"),
            (r#""request_id":"req_011CSHoEeqs5C35K2UUqR7Fy""#, r#""request_id":"req_ours""#),
        ] {
            assert_eq!(clean(from), to);
        }
    }

    #[test]
    fn an_escape_ends_a_word() {
        let ids = ["org-AbCd1234EfGh", "proj_abc123", "wrkspc_01Jw", "uprof_011CZ", "user-AbCdEfGh12", "blc_at_1234"];
        for id in ids.into_iter().chain(["blc_pt_1234", "sk-blc-0000", "sk-ant-api03", "sk-aaaaaaaaaaaaaaaaaaaa"]) {
            for escape in ["\\n", "\\t", "\\r", "\\u0022", "\\\"", "\\/", "\\\\"] {
                assert_eq!(clean(&format!("for:{escape}{id}{escape}x")), format!("for:{escape}[removed]{escape}x"));
            }
        }
    }

    #[test]
    fn plain_words_stay() {
        for text in [
            "A user-defined tool in an org-specific, org_id or user-provided field",
            "prompt is too long: 1000001 tokens > 1000000 maximum",
            "superuser-ABCDEFGH1 is part of a longer word",
            "req_ id, sk-learn, proj_ and org-level",
            "messages.1.content.0: Invalid `signature` in `thinking` block",
        ] {
            assert_eq!(clean(text), text);
        }
    }

    proptest! {
        #[test]
        fn text_without_ids_passes_byte_for_byte(body in proptest::collection::vec(any::<u8>(), 0..200)) {
            let kept = body.clone();
            // Random bytes that spell a prefix are possible, but not worth a rule.
            prop_assert_eq!(clean_body(&body, "x"), Bytes::from(kept));
        }
    }
}
