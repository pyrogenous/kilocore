//! Login cryptography: the server RSA key, AES-128/CFB8 stream encryption, the
//! session-server hash and offline-mode UUIDs. Pure Rust (no C toolchain needed).

use aes::Aes128;
use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
use md5::Md5;
use rsa::pkcs8::EncodePublicKey;
use rsa::{PrivateKey, PublicKey};
use sha1::{Digest, Sha1};

/// Vanilla uses 1024-bit keys; clients accept any size, but larger keys only make
/// the (per-login) decryption slower.
const KEY_BITS: usize = 1024;

/// The server's RSA key pair, generated once per process.
pub struct ServerKey {
    private: PrivateKey,
    /// SubjectPublicKeyInfo DER, as sent in Encryption Request and hashed for auth.
    public_der: Box<[u8]>,
}

impl ServerKey {
    /// Takes tens of milliseconds: run it off the async runtime.
    pub fn generate() -> Result<Self, rsa::Error> {
        let private = PrivateKey::new(&mut getrandom::SysRng, KEY_BITS)?;
        let public_der = PublicKey::from(&private)
            .to_public_key_der()
            .map_err(|_| rsa::Error::Internal)?
            .into_vec()
            .into_boxed_slice();
        Ok(Self {
            private,
            public_der,
        })
    }

    pub fn public_der(&self) -> &[u8] {
        &self.public_der
    }

    /// PKCS#1 v1.5 decryption. Uses implicit rejection: a bad padding yields random
    /// bytes rather than an error, so the caller must check the verify token.
    pub fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, rsa::Error> {
        self.private.pkcs1v15_decrypt(ciphertext)
    }

    #[cfg(test)]
    pub fn public(&self) -> PublicKey {
        PublicKey::from(&self.private)
    }
}

/// Random bytes from the OS (verify tokens).
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // The OS RNG failing is not recoverable in any useful way.
    getrandom::fill(&mut b).expect("OS random number generator failed");
    b
}

/// AES-128 in CFB8 mode, as Minecraft uses it: key = IV = shared secret, one
/// instance per direction, running for the lifetime of the connection.
pub struct Cfb8 {
    cipher: Aes128,
    shift: [u8; 16],
}

impl Cfb8 {
    pub fn new(secret: &[u8; 16]) -> Self {
        Self {
            cipher: Aes128::new(&Array::from(*secret)),
            shift: *secret,
        }
    }

    #[inline]
    fn keystream_byte(&self) -> u8 {
        let mut block = Array::from(self.shift);
        self.cipher.encrypt_block(&mut block);
        block[0]
    }

    #[inline]
    fn push(&mut self, ciphertext: u8) {
        self.shift.copy_within(1.., 0);
        self.shift[15] = ciphertext;
    }

    pub fn encrypt(&mut self, buf: &mut [u8]) {
        for b in buf {
            *b ^= self.keystream_byte();
            self.push(*b);
        }
    }

    pub fn decrypt(&mut self, buf: &mut [u8]) {
        for b in buf {
            let c = *b;
            *b ^= self.keystream_byte();
            self.push(c);
        }
    }
}

/// The `serverId` sent to the session server: SHA-1 over server id, shared secret
/// and public key, printed as a signed (two's complement) hex number.
pub fn server_hash(server_id: &str, secret: &[u8], public_der: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(server_id.as_bytes());
    h.update(secret);
    h.update(public_der);
    let mut digest: [u8; 20] = h.finalize().into();
    let negative = digest[0] & 0x80 != 0;
    if negative {
        // Two's complement negation: invert, then add one.
        let mut carry = true;
        for b in digest.iter_mut().rev() {
            *b = !*b;
            if carry {
                (*b, carry) = b.overflowing_add(1);
            }
        }
    }
    let mut out = String::with_capacity(41);
    if negative {
        out.push('-');
    }
    let hex = super::hex(&digest);
    out.push_str(hex.trim_start_matches('0'));
    if out.is_empty() || out == "-" {
        out.push('0');
    }
    out
}

/// Offline-mode UUID, as vanilla derives it: version 3 (MD5) of "OfflinePlayer:<name>".
pub fn offline_uuid(name: &str) -> u128 {
    let mut h = Md5::new();
    h.update(b"OfflinePlayer:");
    h.update(name.as_bytes());
    let mut b: [u8; 16] = h.finalize().into();
    b[6] = (b[6] & 0x0f) | 0x30; // version 3
    b[8] = (b[8] & 0x3f) | 0x80; // IETF variant
    u128::from_be_bytes(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn cfb8_matches_nist_vector() {
        // NIST SP 800-38A, F.3.7 CFB8-AES128.Encrypt.
        let key: [u8; 16] = unhex("2b7e151628aed2a6abf7158809cf4f3c")
            .try_into()
            .unwrap();
        let iv: [u8; 16] = unhex("000102030405060708090a0b0c0d0e0f")
            .try_into()
            .unwrap();
        let plain = unhex("6bc1bee22e409f96e93d7e117393172aae2d");
        let expected = unhex("3b79424c9c0dd436bace9e0ed4586a4f32b9");

        let mut c = Cfb8 {
            cipher: Aes128::new(&Array::from(key)),
            shift: iv,
        };
        let mut buf = plain.clone();
        c.encrypt(&mut buf);
        assert_eq!(buf, expected);

        let mut d = Cfb8 {
            cipher: Aes128::new(&Array::from(key)),
            shift: iv,
        };
        d.decrypt(&mut buf);
        assert_eq!(buf, plain);
    }

    #[test]
    fn cfb8_is_a_stream() {
        // Encrypting in pieces equals encrypting at once.
        let secret = [7u8; 16];
        let data: Vec<u8> = (0..100u8).collect();
        let mut whole = data.clone();
        Cfb8::new(&secret).encrypt(&mut whole);
        let mut parts = data.clone();
        let mut c = Cfb8::new(&secret);
        let (a, b) = parts.split_at_mut(37);
        c.encrypt(a);
        c.encrypt(b);
        assert_eq!(whole, parts);
        let mut d = Cfb8::new(&secret);
        d.decrypt(&mut parts[..50]);
        d.decrypt(&mut parts[50..]);
        assert_eq!(parts, data);
    }

    #[test]
    fn rsa_roundtrip_and_verify_token() {
        let key = ServerKey::generate().unwrap();
        // DER SubjectPublicKeyInfo starts with a SEQUENCE.
        assert_eq!(key.public_der()[0], 0x30);
        let token = random::<4>();
        let secret = random::<16>();
        let public = key.public();
        let enc_token = public.pkcs1v15_encrypt(&token).unwrap();
        let enc_secret = public.pkcs1v15_encrypt(&secret).unwrap();
        assert_eq!(enc_token.len(), KEY_BITS / 8);
        assert_eq!(key.decrypt(&enc_token).unwrap(), token);
        assert_eq!(key.decrypt(&enc_secret).unwrap(), secret);

        // Tampered ciphertext: no panic, and the token check fails.
        let mut bad = enc_token.clone();
        bad[10] ^= 1;
        assert_ne!(key.decrypt(&bad).ok().as_deref(), Some(&token[..]));
        // Wrong length is an error, not a panic.
        assert!(key.decrypt(&enc_token[..10]).is_err());
        assert!(key.decrypt(&[]).is_err());
    }

    #[test]
    fn server_hash_matches_known_values() {
        // Known digests of the names alone (empty secret and key).
        assert_eq!(
            server_hash("Notch", &[], &[]),
            "4ed1f46bbe04bc756bcb17c0c7ce3e4632f06a48"
        );
        assert_eq!(
            server_hash("jeb_", &[], &[]),
            "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1"
        );
        assert_eq!(
            server_hash("simon", &[], &[]),
            "88e16a1019277b15d58faf0541e11910eb756f6"
        );
    }

    #[test]
    fn offline_uuids() {
        assert_eq!(
            format!("{:032x}", offline_uuid("Notch")),
            "b50ad385829d3141a2167e7d7539ba7f"
        );
    }
}
