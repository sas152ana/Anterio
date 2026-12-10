use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

type HmacSha256 = Hmac<Sha256>;

const PLAYER_AUTH_DOMAIN: &[u8] = b"ANTERIO_PLAYER_AUTH_V1:";
const SERVER_AUTH_DOMAIN: &[u8] = b"ANTERIO_SERVER_AUTH_V1:";
const VERIFIER_STRETCH_ROUNDS: usize = 4096;

#[inline]
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

#[inline]
pub fn sha256_hex(data: &[u8]) -> String {
    bytes_to_hex(&sha256_bytes(data))
}

pub fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

pub fn hex_to_bytes_32(hex: &str) -> Option<[u8; 32]> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = trimmed.as_bytes()[i * 2];
        let lo = trimmed.as_bytes()[i * 2 + 1];
        let nibble = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        out[i] = (nibble(hi)? << 4) | nibble(lo)?;
    }
    Some(out)
}

pub fn generate_random_32() -> [u8; 32] {
    let mut buf = [0u8; 32];
    if getrandom::getrandom(&mut buf).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0x55AA_1234_9988);
        let h = sha256_bytes(&nanos.to_le_bytes());
        buf.copy_from_slice(&h);
        buf = sha256_bytes(&buf);
    }
    buf
}

pub fn generate_random_u64() -> u64 {
    let b = generate_random_32();
    u64::from_le_bytes(b[0..8].try_into().unwrap())
}

fn stretch_password(domain: &[u8], password: &str) -> [u8; 32] {
    let mut state = {
        let mut h = Sha256::new();
        h.update(domain);
        h.update(password.as_bytes());
        let res: [u8; 32] = h.finalize().into();
        res
    };
    for round in 0..VERIFIER_STRETCH_ROUNDS {
        let mut h = Sha256::new();
        h.update(&state);
        h.update(&(round as u32).to_le_bytes());
        h.update(domain);
        state = h.finalize().into();
    }
    state
}

pub fn derive_player_password_verifier(password: &str) -> [u8; 32] {
    stretch_password(PLAYER_AUTH_DOMAIN, password)
}

pub fn derive_server_password_verifier(password: &str) -> [u8; 32] {
    stretch_password(SERVER_AUTH_DOMAIN, password)
}

pub fn compute_challenge_proof(verifier: &[u8; 32], nonce: &[u8; 32]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(verifier).expect("HMAC key size valid");
    mac.update(b"ANTERIO_CHALLENGE_V1:");
    mac.update(nonce);
    mac.finalize().into_bytes().into()
}

pub fn verify_challenge_proof(
    stored_verifier: &[u8; 32],
    nonce: &[u8; 32],
    client_proof: &[u8; 32],
) -> bool {
    let mut mac =
        <HmacSha256 as Mac>::new_from_slice(stored_verifier).expect("HMAC key size valid");
    mac.update(b"ANTERIO_CHALLENGE_V1:");
    mac.update(nonce);
    mac.verify_slice(client_proof).is_ok()
}

pub fn canonical_net_tex_key(raw_bytes: &[u8], orig_path_or_name: &str) -> String {
    let hash_hex = sha256_hex(raw_bytes);
    let ext = std::path::Path::new(orig_path_or_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif"))
        .unwrap_or_else(|| {
            if raw_bytes.starts_with(b"GIF8") {
                "gif".to_string()
            } else if raw_bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
                "jpg".to_string()
            } else if raw_bytes.starts_with(b"BM") {
                "bmp".to_string()
            } else {
                "png".to_string()
            }
        });
    format!("net_tex://{}.{}", hash_hex, ext)
}

pub struct EphemeralKeyPair {
    secret: StaticSecret,
    pub public: [u8; 32],
}

impl EphemeralKeyPair {
    pub fn generate() -> Self {
        let raw = generate_random_32();
        let secret = StaticSecret::from(raw);
        let public = PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }

    pub fn derive_session_keys(
        &self,
        peer_public: &[u8; 32],
        server_nonce: &[u8; 32],
        is_server: bool,
    ) -> ([u8; 32], [u8; 32]) {
        let peer_pk = PublicKey::from(*peer_public);
        let shared = self.secret.diffie_hellman(&peer_pk);

        let mut h_c2s = Sha256::new();
        h_c2s.update(b"ANTERIO_SESSION_C2S_V1:");
        h_c2s.update(shared.as_bytes());
        h_c2s.update(server_nonce);
        let key_c2s: [u8; 32] = h_c2s.finalize().into();

        let mut h_s2c = Sha256::new();
        h_s2c.update(b"ANTERIO_SESSION_S2C_V1:");
        h_s2c.update(shared.as_bytes());
        h_s2c.update(server_nonce);
        let key_s2c: [u8; 32] = h_s2c.finalize().into();

        if is_server {
            (key_s2c, key_c2s)
        } else {
            (key_c2s, key_s2c)
        }
    }
}

pub struct SessionCipher {
    tx_cipher: ChaCha20Poly1305,
    rx_cipher: ChaCha20Poly1305,
    tx_prefix: [u8; 4],
    rx_prefix: [u8; 4],
    tx_seq: u64,
    rx_max_seq: u64,
    rx_window: [u64; 4],
    rx_initialized: bool,
}

impl SessionCipher {
    pub fn new(tx_key: [u8; 32], rx_key: [u8; 32], is_server: bool) -> Self {
        let (tx_prefix, rx_prefix) = if is_server {
            (*b"S2C1", *b"C2S1")
        } else {
            (*b"C2S1", *b"S2C1")
        };
        Self {
            tx_cipher: ChaCha20Poly1305::new(Key::from_slice(&tx_key)),
            rx_cipher: ChaCha20Poly1305::new(Key::from_slice(&rx_key)),
            tx_prefix,
            rx_prefix,
            tx_seq: 1,
            rx_max_seq: 0,
            rx_window: [0u64; 4],
            rx_initialized: false,
        }
    }

    #[inline]
    fn make_nonce(prefix: [u8; 4], seq: u64) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[0..4].copy_from_slice(&prefix);
        n[4..12].copy_from_slice(&seq.to_le_bytes());
        n
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let seq = self.tx_seq;
        self.tx_seq = self.tx_seq.wrapping_add(1).max(1);
        let nonce_bytes = Self::make_nonce(self.tx_prefix, seq);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = self
            .tx_cipher
            .encrypt(nonce, plaintext)
            .map_err(|_| "Encrypt failed".to_string())?;
        let mut out = Vec::with_capacity(8 + ct.len());
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn decrypt(&mut self, packet: &[u8]) -> Result<Vec<u8>, String> {
        if packet.len() < 8 + 16 {
            return Err("Encrypted packet too short".to_string());
        }
        let seq = u64::from_le_bytes(packet[0..8].try_into().unwrap());
        if seq == 0 {
            return Err("Invalid sequence 0".to_string());
        }
        if self.rx_initialized && seq <= self.rx_max_seq {
            let diff = self.rx_max_seq - seq;
            if diff >= 256
                || ((self.rx_window[(diff / 64) as usize] >> (diff % 64)) & 1) != 0
            {
                return Err("Replay or stale packet".to_string());
            }
        }

        let nonce_bytes = Self::make_nonce(self.rx_prefix, seq);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let pt = self
            .rx_cipher
            .decrypt(nonce, &packet[8..])
            .map_err(|_| "Decrypt/MAC check failed".to_string())?;

        if !self.rx_initialized {
            self.rx_initialized = true;
            self.rx_max_seq = seq;
            self.rx_window = [1, 0, 0, 0];
        } else if seq > self.rx_max_seq {
            let shift = seq - self.rx_max_seq;
            if shift >= 256 {
                self.rx_window = [1, 0, 0, 0];
            } else {
                let word_shift = (shift / 64) as usize;
                let bit_shift = (shift % 64) as u32;
                let mut next = [0u64; 4];
                for i in 0..4 {
                    if i >= word_shift {
                        next[i] = self.rx_window[i - word_shift] << bit_shift;
                        if bit_shift > 0 && i > word_shift {
                            next[i] |= self.rx_window[i - word_shift - 1] >> (64 - bit_shift);
                        }
                    }
                }
                next[0] |= 1;
                self.rx_window = next;
            }
            self.rx_max_seq = seq;
        } else {
            let diff = self.rx_max_seq - seq;
            self.rx_window[(diff / 64) as usize] |= 1u64 << (diff % 64);
        }

        Ok(pt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_password_verifier_and_challenge() {
        let v1 = derive_player_password_verifier("secret123");
        let v2 = derive_player_password_verifier("secret123");
        let v3 = derive_player_password_verifier("wrong");
        assert_eq!(v1, v2);
        assert_ne!(v1, v3);

        let nonce = generate_random_32();
        let proof = compute_challenge_proof(&v1, &nonce);
        assert!(verify_challenge_proof(&v1, &nonce, &proof));
        assert!(!verify_challenge_proof(&v3, &nonce, &proof));
    }

    #[test]
    fn test_ecdh_and_cipher_roundtrip() {
        let alice = EphemeralKeyPair::generate();
        let bob = EphemeralKeyPair::generate();
        let nonce = generate_random_32();

        let (a_tx, a_rx) = alice.derive_session_keys(&bob.public, &nonce, false);
        let (b_tx, b_rx) = bob.derive_session_keys(&alice.public, &nonce, true);
        assert_eq!(a_tx, b_rx);
        assert_eq!(a_rx, b_tx);

        let mut c_alice = SessionCipher::new(a_tx, a_rx, false);
        let mut c_bob = SessionCipher::new(b_tx, b_rx, true);

        let ct = c_alice.encrypt(b"hello anterio").unwrap();
        let pt = c_bob.decrypt(&ct).unwrap();
        assert_eq!(pt, b"hello anterio");

        assert!(c_bob.decrypt(&ct).is_err());

        // Проверка out-of-order доставки в 256-пакетном окне
        let delayed = c_alice.encrypt(b"delayed_pkt").unwrap();
        for _ in 0..140 {
            let p = c_alice.encrypt(b"burst").unwrap();
            assert!(c_bob.decrypt(&p).is_ok());
        }
        assert_eq!(c_bob.decrypt(&delayed).unwrap(), b"delayed_pkt");
        assert!(c_bob.decrypt(&delayed).is_err());

        let too_old = c_alice.encrypt(b"too_old").unwrap();
        for _ in 0..260 {
            let p = c_alice.encrypt(b"burst2").unwrap();
            assert!(c_bob.decrypt(&p).is_ok());
        }
        assert!(c_bob.decrypt(&too_old).is_err());
    }
}