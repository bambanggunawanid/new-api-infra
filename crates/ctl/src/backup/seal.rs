//! Copies as files: compressed, then encrypted to a public key. Any `age` program can open them with the private key,
//! which is not on this machine.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write as _};
use std::iter;
use std::path::Path;

use blance_common::Secret;
use data_encoding::HEXLOWER;
use sha2::{Digest as _, Sha256};

use super::key::{Private, Public};
use crate::trouble::{At as _, Result, Trouble};

/// Writes `from` compressed and encrypted to `to`. The file is on the disk when this returns.
pub fn seal(from: &Path, to: &Path, public_key: &str) -> Result<()> {
    let public = Public::parse(public_key)
        .ok_or_else(|| Trouble::new("BACKUP_AGE_RECIPIENT is not a public key.").next("blancectl env check"))?;
    let age = age::Encryptor::with_recipients(iter::once(public.recipient()))
        .map_err(|error| Trouble::new(format!("cannot encrypt: {error}")))?;
    let mut source = File::open(from).at(from)?;
    let target = File::create(to).at(to)?;
    let sealed = age.wrap_output(BufWriter::new(&target)).at(to)?;
    let mut packed = zstd::Encoder::new(sealed, 3).at(to)?;
    packed.include_checksum(true).at(to)?;
    io::copy(&mut source, &mut packed).at(from)?;
    let sealed = packed.finish().at(to)?;
    sealed.finish().at(to)?.flush().at(to)?;
    target.sync_all().at(to)
}

/// Opens a sealed file. Changed or cut files are refused.
pub fn unseal(from: &Path, to: &Path, private_key: &Secret<String>) -> Result<()> {
    let private = Private::parse(private_key)?;
    let age = age::Decryptor::new_buffered(BufReader::new(File::open(from).at(from)?)).map_err(|_| {
        Trouble::new(format!("{} is not an encrypted copy, or it is damaged.", from.display()))
            .next("Take another copy from the list that blancectl restore shows")
    })?;
    let plain = age.decrypt(iter::once(private.identity())).map_err(|_| {
        Trouble::new("This private key does not open the copy.").next(format!(
            "The key on paper must belong to the public key {}. Older copies may need an older key",
            private.public
        ))
    })?;
    let mut target = File::create(to).at(to)?;
    let mut unpacked = zstd::Decoder::new(plain).at(from)?;
    io::copy(&mut unpacked, &mut target)
        .map_err(|error| Trouble::new(format!("{} is damaged: {error}", from.display())))?;
    target.sync_all().at(to)
}

/// Whether the file begins as an age file for one of our kinds of keys. It cannot be opened here, so this and the checksum are
/// all that can be said without the private key.
pub fn looks_sealed(path: &Path) -> Result<bool> {
    let mut head = Vec::new();
    File::open(path).at(path)?.take(200).read_to_end(&mut head).at(path)?;
    Ok(["X25519", "mlkem768x25519"]
        .iter()
        .any(|k| head.starts_with(format!("age-encryption.org/v1\n-> {k} ").as_bytes())))
}

pub fn checksum(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    let mut file = File::open(path).at(path)?;
    let mut part = vec![0; 256 * 1024];
    loop {
        let count = file.read(&mut part).at(path)?;
        if count == 0 {
            return Ok(HEXLOWER.encode(&hash.finalize()));
        }
        hash.update(&part[..count]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::key::new_pair;

    #[test]
    fn a_copy_opens_only_with_its_key_and_only_when_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let text: Vec<u8> = (0..400_000_u32).flat_map(|n| n.wrapping_mul(n).to_le_bytes()).collect();
        std::fs::write(path("db"), &text).unwrap();
        let (key, public) = new_pair();
        seal(&path("db"), &path("sealed"), &public).unwrap();
        assert!(looks_sealed(&path("sealed")).unwrap());
        assert!(!looks_sealed(&path("db")).unwrap());
        unseal(&path("sealed"), &path("again"), &key).unwrap();
        assert_eq!(std::fs::read(path("again")).unwrap(), text);
        assert_eq!(checksum(&path("again")).unwrap(), checksum(&path("db")).unwrap());

        let error = unseal(&path("sealed"), &path("again"), &new_pair().0).unwrap_err();
        assert!(error.what.contains("does not open"), "{error}");
        let mut bytes = std::fs::read(path("sealed")).unwrap();
        bytes.truncate(bytes.len() - 100);
        std::fs::write(path("cut"), &bytes).unwrap();
        assert!(unseal(&path("cut"), &path("again"), &key).unwrap_err().what.contains("damaged"));
        assert!(unseal(&path("db"), &path("again"), &key).unwrap_err().what.contains("not an encrypted copy"));
    }
}
