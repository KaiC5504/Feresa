//! The owner's push key, set from the window.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_protocol::*;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};

use super::lab::{Lab, Window};

/// A file name that carries the key's id.
pub const NAMED: &str = "AuthKey_ABCDE12345.p8";

pub fn new_key() -> String {
    let random = SystemRandom::new();
    let key = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).unwrap();
    pem(key.as_ref())
}

fn pem(der: &[u8]) -> String {
    let body = STANDARD.encode(der);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|line| std::str::from_utf8(line).unwrap())
        .collect();
    let label = "PRIVATE KEY";
    format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        lines.join("\n")
    )
}

pub async fn set(
    window: &mut Window,
    folder: &Path,
    name: &str,
    content: &str,
    key_id: Option<&str>,
) -> Result<PhoneStatus, RpcError> {
    let file = folder.join(name);
    std::fs::write(&file, content).unwrap();
    let params = PhoneSetPushKeyParams {
        path: file.to_str().unwrap().into(),
        key_id: key_id.map(Into::into),
    };
    window.call::<PhoneSetPushKey>(params).await
}

#[tokio::test]
async fn a_push_key_must_be_one_from_apple_with_its_id() {
    let mut lab = Lab::new().await;
    let key = new_key();
    let refused = [
        (NAMED, "not a key", None),
        (NAMED, &*pem(b"nor this"), None),
        ("key.p8", &*key, None),
        ("AuthKey_ABC.p8", &*key, None),
        ("key.p8", &*key, Some("ABC-E12345")),
    ];
    for (name, content, id) in refused {
        let err = set(&mut lab.window, lab.folders.path(), name, content, id)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest, "{name} {id:?}");
        assert!(!err.message.contains("PRIVATE"));
    }
    let err = set(&mut lab.window, lab.folders.path(), "key.p8", &key, None)
        .await
        .unwrap_err();
    assert!(err.message.contains("Key ID"), "{}", err.message);
    assert!(lab.status().await.push_key.is_none());

    let named = set(&mut lab.window, lab.folders.path(), NAMED, &key, None).await;
    let shown = named.unwrap().push_key.unwrap();
    assert_eq!(shown.file_name, NAMED);
    let given = set(
        &mut lab.window,
        lab.folders.path(),
        "key.p8",
        &key,
        Some(" abcde12345 "),
    )
    .await;
    assert_eq!(given.unwrap().push_key.unwrap().file_name, "key.p8");

    let mut lab = lab.restart().await;
    let kept = lab.status().await.push_key.unwrap();
    assert_eq!(kept.file_name, "key.p8");
    let test = lab.window.call::<PhoneTestPush>(Empty {}).await;
    let err = test.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    assert_eq!(err.message, "Set a push key and pair a phone first.");
    lab.stop().await;
}
