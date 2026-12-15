use super::{text, validation_result};
use crate::{
    access::{WebResult, internal},
    v4::{bad_request, input::WriteResult},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
use x509_cert::der::SecretDocument;

const APPLE: &str = "apple-app-store";
const GOOGLE: &str = "google-play";

fn protection_field(slug: &str) -> WebResult<&'static str> {
    match slug {
        APPLE => Ok("app_store_protected_refs"),
        GOOGLE => Ok("google_play_protected_refs"),
        _ => Err(bad_request("Unknown mobile integration")),
    }
}

fn private_key(value: &str) -> bool {
    // Limit this parser to one complete unencrypted PEM, excluding the SSH container.
    let pem = value.trim();
    matches!(
        SecretDocument::from_pem(pem),
        Ok(("PRIVATE KEY" | "EC PRIVATE KEY" | "RSA PRIVATE KEY", _))
    ) && russh::keys::decode_secret_key(pem, None).is_ok()
}

fn service_account(value: &str) -> bool {
    // CE's google_service_account_key schema permits additional fields.
    let Ok(data) = serde_json::from_str::<Value>(value) else {
        return false;
    };
    data["type"] == "service_account"
        && [
            "project_id",
            "private_key_id",
            "private_key",
            "client_email",
            "client_id",
            "auth_uri",
            "token_uri",
            "auth_provider_x509_cert_url",
            "client_x509_cert_url",
        ]
        .iter()
        .all(|&field| data[field].is_string())
}

pub(super) fn validate(slug: &str, properties: &mut Value) -> WriteResult<()> {
    static PACKAGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*){1,20}\z").unwrap()
    });
    let protection = protection_field(slug)?;
    if properties[protection].is_null() {
        properties[protection] = json!(true);
    }
    let mut errors = Vec::new();
    let mut check = |field: &str, valid: fn(&str) -> bool, reason: &str| {
        let value = properties[field].as_str().unwrap_or_default();
        let mut messages = Vec::new();
        if value.trim().is_empty() {
            messages.push("can't be blank");
        }
        if !valid(value) {
            messages.push(reason);
        }
        if !messages.is_empty() {
            errors.push(format!(":{field}=>{messages:?}"));
        }
    };
    if slug == APPLE {
        check(
            "app_store_issuer_id",
            |s| uuid::Uuid::try_parse(s).is_ok_and(|id| id.to_string() == s),
            "is invalid",
        );
        check(
            "app_store_key_id",
            |s| {
                s.bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                    && s.bytes().any(|c| c.is_ascii_uppercase())
                    && s.bytes().any(|c| c.is_ascii_digit())
            },
            "is invalid",
        );
        check(
            "app_store_private_key",
            private_key,
            "must be a valid PEM private key",
        );
        check("app_store_private_key_file_name", |_| true, "");
    } else {
        check(
            "service_account_key",
            service_account,
            "must be a valid json schema",
        );
        check("service_account_key_file_name", |_| true, "");
        check("package_name", |s| PACKAGE.is_match(s), "is invalid");
    }
    validation_result(errors, false)
}

// Ruby Base64.encode64 emits 60 columns, including a final LF.
fn apple_key(value: &str) -> String {
    let mut result = String::new();
    for block in value.as_bytes().chunks(45) {
        STANDARD.encode_string(block, &mut result);
        result.push('\n');
    }
    result
}

pub(super) fn variables(slug: &str, props: &Value, protected: bool) -> WebResult<Vec<Value>> {
    if props[protection_field(slug)?] != false && !protected {
        return Ok(Vec::new());
    }
    let field = |key| text(props, key).ok_or_else(|| internal("missing mobile integration field"));
    let var = |key: &str, value: &str, masked: bool| json!({"key":key, "value":value, "masked":masked, "public":false});
    Ok(if slug == APPLE {
        vec![
            var(
                "APP_STORE_CONNECT_API_KEY_ISSUER_ID",
                field("app_store_issuer_id")?,
                true,
            ),
            var(
                "APP_STORE_CONNECT_API_KEY_KEY",
                &apple_key(field("app_store_private_key")?),
                true,
            ),
            var(
                "APP_STORE_CONNECT_API_KEY_KEY_ID",
                field("app_store_key_id")?,
                true,
            ),
            var(
                "APP_STORE_CONNECT_API_KEY_IS_KEY_CONTENT_BASE64",
                "true",
                false,
            ),
        ]
    } else {
        vec![
            var("SUPPLY_JSON_KEY_DATA", field("service_account_key")?, true),
            var("SUPPLY_PACKAGE_NAME", field("package_name")?, false),
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair},
    };
    use x509_cert::der::pem::LineEnding;

    #[test]
    fn apple_checks_private_key_contents_and_preserves_fastlane_line_breaks() {
        let der =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new())
                .unwrap();
        let pem = SecretDocument::try_from(der.as_ref())
            .unwrap()
            .to_pem("PRIVATE KEY", LineEnding::LF)
            .unwrap();
        let mut settings = json!({
            "app_store_issuer_id":"ab123456-0000-0000-0000-000000000000",
            "app_store_key_id":"TEST1",
            "app_store_private_key":pem.as_str(),
            "app_store_private_key_file_name":"AuthKey.p8"
        });
        assert!(validate(APPLE, &mut settings).is_ok());
        assert_eq!(settings["app_store_protected_refs"], true);
        assert!(variables(APPLE, &settings, false).is_ok_and(|v| v.is_empty()));
        let vars = variables(APPLE, &settings, true).ok().unwrap();
        assert_eq!(vars.len(), 4);
        let encoded = vars[1]["value"].as_str().unwrap();
        assert!(encoded.ends_with('\n'));
        assert!(encoded.lines().all(|line| line.len() <= 60));
        assert_eq!(encoded.lines().next().unwrap().len(), 60);
        assert!(STANDARD.decode(encoded.replace('\n', "")).unwrap() == pem.as_bytes());
        assert_eq!(vars[3]["value"], "true");
        for (field, invalid) in [
            (
                "app_store_issuer_id",
                "AB123456-0000-0000-0000-000000000000",
            ),
            ("app_store_key_id", "123"),
            ("app_store_key_id", "ABC"),
            ("app_store_key_id", "test1"),
            (
                "app_store_private_key",
                "-----BEGIN PRIVATE KEY-----\nMAA=\n-----END PRIVATE KEY-----",
            ),
            ("app_store_private_key_file_name", "  "),
        ] {
            let mut copy = settings.clone();
            copy[field] = json!(invalid);
            assert!(validate(APPLE, &mut copy).is_err(), "{field}");
        }
    }

    #[test]
    fn google_enforces_package_and_service_account_schema_without_rewriting_credentials() {
        let raw = r#"{ "type": "service_account", "project_id":"test", "client_id":"test",
            "private_key":"synthetic","private_key_id":"test","client_email":"test@example.test",
            "auth_uri":"test","token_uri":"test","auth_provider_x509_cert_url":"test",
            "client_x509_cert_url":"test","universe_domain":"example.test" }"#;
        let mut settings = json!({
            "package_name":"com.us_test.App2",
            "service_account_key":raw,
            "service_account_key_file_name":"credentials.json"
        });
        assert!(validate(GOOGLE, &mut settings).is_ok());
        assert_eq!(settings["google_play_protected_refs"], true);
        assert!(variables(GOOGLE, &settings, false).is_ok_and(|v| v.is_empty()));
        settings["google_play_protected_refs"] = json!(false);
        assert!(validate(GOOGLE, &mut settings).is_ok());
        let vars = variables(GOOGLE, &settings, false).ok().unwrap();
        assert_eq!(vars.len(), 2);
        assert!(vars[0]["value"] == raw);
        assert_eq!(vars[0]["masked"], true);
        assert_eq!(vars[1]["masked"], false);
        assert!(vars.iter().all(|v| v["public"] == false));
        for invalid in ["com", "a.1a", "a._b", "a..c", "a.b-c", "a.é"] {
            let mut copy = settings.clone();
            copy["package_name"] = json!(invalid);
            assert!(validate(GOOGLE, &mut copy).is_err());
        }
        let mut data: Value = serde_json::from_str(raw).unwrap();
        data["client_id"] = json!(123);
        for invalid in [
            "{",
            "{}",
            &data.to_string(),
            &raw.replace("service_account", "other"),
        ] {
            settings["service_account_key"] = json!(invalid);
            assert!(validate(GOOGLE, &mut settings).is_err());
        }
    }
}
