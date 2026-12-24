//! What a release is, and how it proves where it comes from.

pub mod registry;

use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};

use crate::trouble::{Result, Trouble};

/// The name of the signed file and of its signature, in the registry and in `releases/<digest>/`.
pub const FILE: &str = "release.json";
pub const SIGNATURE: &str = "release.json.minisig";

/// `release.json`: what the build signs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// `sha256:` and 64 hexadecimal characters.
    pub digest: String,
    /// Counts up with every release. A lower one is refused.
    pub sequence: u64,
    /// `ghcr.io/<owner>/blance`
    #[serde(default)]
    pub image: String,
    /// Version of the program, `0.4.0`.
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub commit: String,
    /// When it was built.
    #[serde(default)]
    pub at: String,
}

impl Release {
    /// A digest somebody asked for, before anything about it was checked.
    pub fn asked(digest: &str) -> Result<Self> {
        let digest = digest.trim();
        if !is_digest(digest) {
            return Err(Trouble::new(format!("\"{digest}\" is not a digest."))
                .next("Write sha256: and 64 characters 0-9 and a-f, as the image workflow prints them"));
        }
        Ok(Self { digest: digest.to_owned(), ..Self::default() })
    }

    /// For messages: `release 12 (1a2b3c4d5e6f)`.
    pub fn short(&self) -> String {
        let hex: String = self.digest.trim_start_matches("sha256:").chars().take(12).collect();
        if self.sequence == 0 { hex } else { format!("release {} ({hex})", self.sequence) }
    }
}

pub fn is_digest(text: &str) -> bool {
    text.strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// `1.30.9-alpine@sha256:…` or a whole reference: the digest decides, the part in front is for people.
pub fn is_pinned(reference: &str) -> bool {
    reference.split_once('@').is_some_and(|(label, digest)| !label.is_empty() && is_digest(digest))
}

/// Checks the signature over the bytes as they came, and only then reads them.
pub fn open(file: &[u8], signature: &str, public_key: &str) -> Result<Release> {
    let key = public_key_from(public_key)?;
    let signature = Signature::decode(signature)
        .map_err(|error| Trouble::new(format!("The signature of the release cannot be read: {error}")))?;
    key.verify(file, &signature, false).map_err(|_| {
        Trouble::new("The release is not signed with the key in RELEASE_PUBLIC_KEY. It was not used.").next(
            "Compare RELEASE_PUBLIC_KEY in /opt/blance/.env with the key of the image workflow. If they are equal, \
             somebody else made this image",
        )
    })?;
    let release: Release = serde_json::from_slice(file)
        .map_err(|error| Trouble::new(format!("The signed release file cannot be read: {error}")))?;
    if !is_digest(&release.digest) || release.sequence == 0 {
        return Err(Trouble::new("The signed release file has no digest or no sequence number."));
    }
    Ok(release)
}

/// The key as minisign prints it: the long line alone, or the file with its comment.
pub fn public_key_from(text: &str) -> Result<PublicKey> {
    let line = text.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or_default();
    PublicKey::from_base64(line).map_err(|_| {
        Trouble::new("RELEASE_PUBLIC_KEY is not a minisign key.").next("Copy the last line of minisign.pub")
    })
}

#[cfg(test)]
pub mod tests {
    use std::io::Cursor;

    use super::*;

    pub fn digest(number: u64) -> String {
        format!("sha256:{number:064x}")
    }

    pub fn release(number: u64) -> Release {
        Release {
            digest: digest(number),
            sequence: number,
            image: "ghcr.io/someone/blance".to_owned(),
            version: format!("0.{number}.0"),
            commit: "c0ffee".to_owned(),
            at: "2026-12-23T07:00:00Z".to_owned(),
        }
    }

    /// A key pair as the build has it.
    pub struct Signer(minisign::KeyPair);

    impl Default for Signer {
        fn default() -> Self {
            Self(minisign::KeyPair::generate_unencrypted_keypair().unwrap())
        }
    }

    impl Signer {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn public(&self) -> String {
            self.0.pk.to_base64()
        }

        pub fn sign(&self, bytes: &[u8]) -> String {
            minisign::sign(Some(&self.0.pk), &self.0.sk, Cursor::new(bytes), None, None).unwrap().into_string()
        }

        pub fn release(&self, release: &Release) -> (Vec<u8>, String) {
            let file = serde_json::to_vec(release).unwrap();
            let signature = self.sign(&file);
            (file, signature)
        }
    }

    #[test]
    fn only_the_signed_bytes_are_read() {
        let signer = Signer::new();
        let (file, signature) = signer.release(&release(12));
        assert_eq!(open(&file, &signature, &signer.public()).unwrap(), release(12));

        let mut changed = file.clone();
        let at = changed.iter().position(|b| *b == b'1').unwrap();
        changed[at] = b'2';
        assert!(open(&changed, &signature, &signer.public()).unwrap_err().what.contains("not signed"));
        assert!(open(&file, &signature, &Signer::new().public()).unwrap_err().what.contains("not signed"));
        assert!(open(&file, "nonsense", &signer.public()).is_err());
        // Broken JSON with a good signature is refused after the signature, with another message.
        let signature = signer.sign(b"{");
        assert!(open(b"{", &signature, &signer.public()).unwrap_err().what.contains("cannot be read"));
        let (file, signature) = signer.release(&Release { sequence: 0, ..release(1) });
        assert!(open(&file, &signature, &signer.public()).is_err());
    }

    /// Made with minisign 0.11, the one of Ubuntu 24.04, as the image workflow calls it.
    #[test]
    fn the_signature_of_the_real_tool_is_accepted() {
        let file = b"{\"digest\":\"sha256:0000000000000000000000000000000000000000000000000000000000000001\",\"sequence\":1201}\n";
        let signature = "untrusted comment: signature from minisign secret key\n\
            RURbjyWMDi37WL5DjZY8zFopDxKBjXikWe0W9cbgzChJ5kdxuNYe0X/O72v5WwxPI0ULqWyAbWaHqy3DP45g+BFDbJHGtudNbwU=\n\
            trusted comment: release 1201\n\
            4S1zfKPEZv9AejXWYFxAF1vl/epQTBLrgCy0AeH69JwJUJ8E0vgSmgXPDph+Bg11evEjNwANYUGPHb4qqft2Dw==\n";
        let line = "RWRbjyWMDi37WACLPv4pyRw9GI631jUL9hVzOVNlouWp1u70kb3KE/JS";
        assert_eq!(open(file, signature, line).unwrap().sequence, 1201);
        // The whole file, as somebody may paste it.
        let whole = format!("untrusted comment: minisign public key 58FB2D0E8C258F5B\n{line}\n");
        assert_eq!(open(file, signature, &whole).unwrap().sequence, 1201);
    }

    #[test]
    fn a_later_field_does_not_break_an_older_tool() {
        let signer = Signer::new();
        let file = format!("{{\"digest\":\"{}\",\"sequence\":3,\"new_field\":[1]}}", digest(3)).into_bytes();
        let signature = signer.sign(&file);
        assert_eq!(open(&file, &signature, &signer.public()).unwrap().sequence, 3);
    }

    #[test]
    fn digests_and_pins() {
        assert!(Release::asked(&digest(1)).is_ok());
        for wrong in ["", "latest", "sha256:12", &digest(1).to_uppercase(), &format!("{} ", &digest(1)[..70])] {
            assert!(Release::asked(wrong).is_err(), "{wrong}");
        }
        assert!(is_pinned(&format!("1.30.9-alpine@{}", digest(1))));
        assert!(!is_pinned("1.30.9-alpine"));
        assert!(!is_pinned(&format!("@{}", digest(1))));
        assert_eq!(release(12).short(), "release 12 (000000000000)");
    }
}
