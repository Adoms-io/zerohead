use crate::{ComputerKeys, LinkError, b64};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hpke::{
    Deserializable, OpModeR, Serializable,
    aead::AesGcm256,
    kdf::HkdfSha256,
    kem::{DhP256HkdfSha256, Kem},
    setup_receiver,
};
use p256::{
    EncodedPoint,
    ecdsa::{Signature, VerifyingKey, signature::Verifier},
};
use rand::rngs::OsRng;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroize;

type KemSuite = DhP256HkdfSha256;
type HpkeReceiver = hpke::aead::AeadCtxR<AesGcm256, HkdfSha256, KemSuite>;

pub fn generate_computer_keys() -> ComputerKeys {
    let (sk, pk) = KemSuite::gen_keypair(&mut OsRng);
    ComputerKeys {
        private_key: sk.to_bytes().to_vec(),
        public_key: pk.to_bytes().to_vec(),
    }
}

#[cfg(test)]
pub(crate) fn key_from_ikm(ikm: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (sk, pk) = KemSuite::derive_keypair(ikm);
    (sk.to_bytes().to_vec(), pk.to_bytes().to_vec())
}

pub(crate) fn hash_b64(bytes: &[u8]) -> String {
    b64(&Sha256::digest(bytes))
}

pub struct SecureChannel {
    receiver: Option<HpkeReceiver>,
    c2d_key: [u8; 32],
    c2d_nonce: [u8; 12],
    expected_d2c_seq: u64,
    next_c2d_seq: u64,
    failed: bool,
}
pub(crate) struct PendingSecureChannel {
    receiver: Option<HpkeReceiver>,
}
impl PendingSecureChannel {
    pub(crate) fn finish(mut self) -> Result<SecureChannel, LinkError> {
        let receiver = self.receiver.take().ok_or(LinkError::Crypto)?;
        let mut key = [0u8; 32];
        let mut nonce = [0u8; 12];
        if receiver
            .export(b"zerohead-connect-e2ee-v1-c2d-key", &mut key)
            .is_err()
        {
            key.zeroize();
            nonce.zeroize();
            return Err(LinkError::Crypto);
        }
        if receiver
            .export(b"zerohead-connect-e2ee-v1-c2d-nonce", &mut nonce)
            .is_err()
        {
            key.zeroize();
            nonce.zeroize();
            return Err(LinkError::Crypto);
        }
        Ok(SecureChannel {
            receiver: Some(receiver),
            c2d_key: key,
            c2d_nonce: nonce,
            expected_d2c_seq: 1,
            next_c2d_seq: 0,
            failed: false,
        })
    }
}

impl SecureChannel {
    pub(crate) fn open_handshake(
        keys: &ComputerKeys,
        computer_id: &str,
        frame: &[u8],
    ) -> Result<(PendingSecureChannel, Vec<u8>, Vec<u8>), LinkError> {
        if frame.len() < 147 || frame[0] != 1 {
            return Err(LinkError::Crypto);
        }
        let enc = &frame[1..66];
        let pk_s_bytes = &frame[66..131];
        if enc[0] != 4 || pk_s_bytes[0] != 4 {
            return Err(LinkError::Crypto);
        }
        let pk_s =
            <KemSuite as Kem>::PublicKey::from_bytes(pk_s_bytes).map_err(|_| LinkError::Crypto)?;
        let enc_key =
            <KemSuite as Kem>::EncappedKey::from_bytes(enc).map_err(|_| LinkError::Crypto)?;
        let sk_r = <KemSuite as Kem>::PrivateKey::from_bytes(keys.private_key_bytes())
            .map_err(|_| LinkError::Crypto)?;
        let info = format!("zerohead-connect-e2ee-v1:{computer_id}");
        let mut ctx = setup_receiver::<AesGcm256, HkdfSha256, KemSuite>(
            &OpModeR::Auth(pk_s),
            &sk_r,
            &enc_key,
            info.as_bytes(),
        )
        .map_err(|_| LinkError::Crypto)?;
        let pt = ctx
            .open(&frame[131..], &frame[..131])
            .map_err(|_| LinkError::Crypto)?;
        Ok((
            PendingSecureChannel {
                receiver: Some(ctx),
            },
            pt,
            pk_s_bytes.to_vec(),
        ))
    }

    pub fn open_device_message(&mut self, frame: &[u8]) -> Result<Vec<u8>, LinkError> {
        if self.failed || frame.len() < 24 || frame.len() > 1_048_576 {
            return self.fail();
        }
        let seq = u64::from_be_bytes(frame[..8].try_into().map_err(|_| LinkError::Crypto)?);
        if seq != self.expected_d2c_seq {
            return self.fail();
        }
        let mut aad = [0u8; 10];
        aad[0] = 1;
        aad[1] = 0;
        aad[2..].copy_from_slice(&frame[..8]);
        let opened = self
            .receiver
            .as_mut()
            .ok_or(LinkError::Crypto)?
            .open(&frame[8..], &aad);
        match opened {
            Ok(mut pt) => {
                let Some(next_seq) = self.expected_d2c_seq.checked_add(1) else {
                    pt.zeroize();
                    return self.fail();
                };
                self.expected_d2c_seq = next_seq;
                Ok(pt)
            }
            Err(_) => self.fail(),
        }
    }

    pub fn seal_computer_message(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, LinkError> {
        if self.failed || plaintext.len() > 1_048_552 {
            return self.fail();
        }
        let seq = self.next_c2d_seq;
        let Some(next_seq) = seq.checked_add(1) else {
            return self.fail();
        };
        let seq_bytes = seq.to_be_bytes();
        let mut nonce = self.c2d_nonce;
        for (i, b) in seq_bytes.iter().enumerate() {
            nonce[i + 4] ^= b;
        }
        let mut aad = [0u8; 10];
        aad[0] = 1;
        aad[1] = 1;
        aad[2..].copy_from_slice(&seq_bytes);
        let cipher = Aes256Gcm::new_from_slice(&self.c2d_key).map_err(|_| LinkError::Crypto)?;
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| LinkError::Crypto)?;
        self.next_c2d_seq = next_seq;
        let mut out = Vec::with_capacity(8 + ct.len());
        out.extend_from_slice(&seq_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    fn fail<T>(&mut self) -> Result<T, LinkError> {
        self.failed = true;
        self.receiver.take();
        self.c2d_key.zeroize();
        self.c2d_nonce.zeroize();
        Err(LinkError::Crypto)
    }

    #[cfg(test)]
    pub(crate) fn force_sequences_for_test(&mut self, d2c: u64, c2d: u64) {
        self.expected_d2c_seq = d2c;
        self.next_c2d_seq = c2d;
    }
}
impl Drop for SecureChannel {
    fn drop(&mut self) {
        self.receiver.take();
        self.c2d_key.zeroize();
        self.c2d_nonce.zeroize();
    }
}

#[derive(Clone, Debug)]
pub struct AccessPassBindings<'a> {
    pub expected_issuer: &'a str,
    pub expected_computer_id: &'a str,
    pub expected_user_id: &'a str,
    pub expected_device_id: &'a str,
    pub expected_device_pub_hash: &'a str,
}

#[derive(Clone, Deserialize)]
pub struct Jwk {
    pub kty: String,
    pub crv: String,
    pub kid: String,
    pub x: String,
    pub y: String,
    pub alg: Option<String>,
    #[serde(rename = "use")]
    pub use_: Option<String>,
}

pub struct AccessPassVerifier {
    process_started: u64,
    replay: Mutex<HashMap<String, u64>>,
}
impl Default for AccessPassVerifier {
    fn default() -> Self {
        Self::new()
    }
}
impl AccessPassVerifier {
    pub fn new() -> Self {
        Self {
            process_started: now_secs(),
            replay: Mutex::new(HashMap::new()),
        }
    }
    pub fn verify(
        &self,
        token: &str,
        jwks: &[Jwk],
        bindings: &AccessPassBindings<'_>,
        now: u64,
        skew: u64,
    ) -> Result<(), LinkError> {
        if bindings.expected_issuer.is_empty()
            || bindings.expected_computer_id.is_empty()
            || bindings.expected_user_id.is_empty()
            || bindings.expected_device_id.is_empty()
            || bindings.expected_device_pub_hash.len() != 43
        {
            return Err(LinkError::Rejected);
        }
        let pieces: Vec<&str> = token.split('.').collect();
        if pieces.len() != 3 || pieces.iter().any(|x| x.is_empty()) {
            return Err(LinkError::Rejected);
        }
        let header: Value =
            serde_json::from_slice(&decode(pieces[0])?).map_err(|_| LinkError::Rejected)?;
        let claims: Value =
            serde_json::from_slice(&decode(pieces[1])?).map_err(|_| LinkError::Rejected)?;
        if !header.is_object() || !claims.is_object() {
            return Err(LinkError::Rejected);
        }
        let sig = decode(pieces[2])?;
        if sig.len() != 64 {
            return Err(LinkError::Rejected);
        }
        if header["alg"] != "ES256" || header["typ"] != "zerohead-access-pass+jwt" {
            return Err(LinkError::Rejected);
        }
        let kid = header["kid"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or(LinkError::Rejected)?;
        let jwk = jwks
            .iter()
            .find(|k| {
                k.kid == kid
                    && k.kty == "EC"
                    && k.crv == "P-256"
                    && k.use_.as_deref().is_none_or(|v| v == "sig")
                    && k.alg.as_deref().is_none_or(|v| v == "ES256")
            })
            .ok_or(LinkError::Rejected)?;
        let x = decode(&jwk.x)?;
        let y = decode(&jwk.y)?;
        if x.len() != 32 || y.len() != 32 {
            return Err(LinkError::Rejected);
        }
        let mut point = Vec::with_capacity(65);
        point.push(4);
        point.extend_from_slice(&x);
        point.extend_from_slice(&y);
        let point = EncodedPoint::from_bytes(point).map_err(|_| LinkError::Rejected)?;
        let verifying =
            VerifyingKey::from_encoded_point(&point).map_err(|_| LinkError::Rejected)?;
        let signature = Signature::from_slice(&sig).map_err(|_| LinkError::Rejected)?;
        verifying
            .verify(
                format!("{}.{}", pieces[0], pieces[1]).as_bytes(),
                &signature,
            )
            .map_err(|_| LinkError::Rejected)?;
        if claims["iss"].as_str() != Some(bindings.expected_issuer)
            || claims["aud"].as_str() != Some(bindings.expected_computer_id)
            || claims["sub"].as_str() != Some(bindings.expected_user_id)
            || claims["sub"].as_str().is_none_or(str::is_empty)
            || claims["device_id"].as_str() != Some(bindings.expected_device_id)
            || claims["device_id"].as_str().is_none_or(str::is_empty)
            || claims["device_pub_hash"].as_str() != Some(bindings.expected_device_pub_hash)
            || claims["scope"] != "computer:connect"
        {
            return Err(LinkError::Rejected);
        }
        let iat = json_integer(&claims["iat"]).ok_or(LinkError::Rejected)?;
        let exp = json_integer(&claims["exp"]).ok_or(LinkError::Rejected)?;
        if exp <= iat
            || exp - iat > 300
            || now >= exp.saturating_add(skew)
            || iat > now.saturating_add(skew)
            || iat < self.process_started.saturating_sub(skew)
        {
            return Err(LinkError::Rejected);
        }
        let jti = claims["jti"]
            .as_str()
            .filter(|x| !x.is_empty())
            .ok_or(LinkError::Rejected)?;
        let mut replay = self.replay.lock().map_err(|_| LinkError::Crypto)?;
        replay.retain(|_, expiry| *expiry > now);
        if replay.contains_key(jti) {
            return Err(LinkError::Rejected);
        }
        replay.insert(jti.to_owned(), exp.saturating_add(skew));
        Ok(())
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn json_integer(value: &serde_json::Value) -> Option<u64> {
    let number = value.as_number()?;
    if let Some(integer) = number.as_u64() {
        return Some(integer);
    }

    // JSON permits integral values with a decimal or exponent spelling (for
    // example, 1764350000.0). Accept those when they are exactly representable
    // as an integer in the IEEE-754 safe range used by JSON consumers.
    let float = number.as_f64()?;
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    (float.is_finite() && float >= 0.0 && float.fract() == 0.0 && float <= MAX_SAFE_INTEGER)
        .then_some(float as u64)
}

fn decode(input: &str) -> Result<Vec<u8>, LinkError> {
    URL_SAFE_NO_PAD
        .decode(input)
        .map_err(|_| LinkError::Rejected)
}
