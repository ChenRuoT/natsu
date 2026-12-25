//! Signs update packages for the release job. Compiled only into the tests and
//! `examples/sign_native_update.rs`; the app itself never signs anything.
//!
//! Keys and signatures are Minisign text wrapped in Base64, the format
//! `verify` reads and `tauri signer` wrote before.
use base64::{engine::general_purpose::STANDARD, Engine};
use minisign::{KeyAlgorithm, KeyPair, PublicKeyBox, SecretKeyBox};
use std::io::Read;

fn unwrap(value: &str, what: &str) -> Result<String, String> {
    STANDARD
        .decode(value.trim())
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| format!("The update {what} is not Base64-wrapped Minisign text"))
}

/// A new `(private, public)` key pair.
pub fn generate(password: &str) -> Result<(String, String), String> {
    // Installed apps verify Ed25519 only; the crate's default is SLH-DSA.
    let pair = KeyPair::generate_encrypted_keypair(KeyAlgorithm::Ed25519, Some(password.into()))
        .map_err(|e| e.to_string())?;
    let private = pair.sk.to_box(None).map_err(|e| e.to_string())?;
    let public = pair.pk.to_box().map_err(|e| e.to_string())?;
    Ok((
        STANDARD.encode(private.into_string()),
        STANDARD.encode(public.into_string()),
    ))
}

/// Signs `data` and checks the result against `public`, so a key pair that does
/// not belong together fails here instead of on users' machines.
pub fn sign(
    data: impl Read,
    name: &str,
    private: &str,
    password: &str,
    public: &str,
) -> Result<String, String> {
    let private = SecretKeyBox::from_string(&unwrap(private, "private key")?)
        .and_then(|key| key.into_secret_key(Some(password.into())))
        .map_err(|e| format!("Cannot read the update private key: {e}"))?;
    let public = PublicKeyBox::from_string(&unwrap(public, "public key")?)
        .and_then(PublicKeyBox::into_public_key)
        .map_err(|e| format!("Cannot read the update public key: {e}"))?;
    if private.algorithm() != KeyAlgorithm::Ed25519 {
        return Err("Installed apps can only verify Ed25519 update keys".into());
    }
    let signature = minisign::sign(
        Some(&public),
        &private,
        data,
        Some(&format!("file:{name}")),
        Some("signature from the Natsu update key"),
    )
    .map_err(|e| format!("Cannot sign {name}: {e}"))?;
    Ok(STANDARD.encode(signature.into_string()))
}
