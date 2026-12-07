//! DKIM: one RSA-2048 key per domain, generated here, used to sign every
//! message whose From is on that domain.

use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use lettre::message::{
    dkim::{DkimCanonicalization, DkimCanonicalizationType, DkimConfig, DkimSigningAlgorithm, DkimSigningKey},
    header::HeaderName,
    Message,
};
use rsa::{
    pkcs1::{EncodeRsaPrivateKey, LineEnding},
    pkcs8::EncodePublicKey,
    RsaPrivateKey, RsaPublicKey,
};

/// A fresh key: (PKCS#1 PEM private key, base64 SubjectPublicKeyInfo for DNS).
/// 2048 bits: 1024 is considered weak, and 4096 does not fit in a DNS TXT
/// record most providers will accept.
pub fn generate() -> Result<(String, String)> {
    let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048)?;
    let private = key.to_pkcs1_pem(LineEnding::LF)?.to_string();
    let public = RsaPublicKey::from(&key).to_public_key_der()?;
    Ok((private, B64.encode(public.as_bytes())))
}

/// The TXT record value to publish at `<selector>._domainkey.<domain>`.
pub fn dns_value(public_key: &str) -> String {
    format!("v=DKIM1; k=rsa; p={public_key}")
}

/// Headers worth signing, if present. From is mandatory; the rest stop a
/// relay or attacker from altering what the reader sees. List-Unsubscribe is
/// signed because Gmail and Yahoo require it to be, for one-click unsubscribe.
const SIGNED: &[&str] = &[
    "From", "To", "Cc", "Subject", "Date", "Message-ID", "Reply-To", "MIME-Version",
    "Content-Type", "List-Unsubscribe", "List-Unsubscribe-Post",
];

pub fn sign(message: &mut Message, domain: &str, selector: &str, private_pem: &str) -> Result<()> {
    let key = DkimSigningKey::new(private_pem, DkimSigningAlgorithm::Rsa)
        .map_err(|e| anyhow!("bad DKIM key for {domain}: {e}"))?;
    let headers = SIGNED
        .iter()
        .filter(|h| message.headers().get_raw(h).is_some())
        .map(|h| HeaderName::new_from_ascii_str(h))
        .collect();
    // relaxed/relaxed survives the whitespace and line-folding changes relays
    // routinely make; "simple" breaks on them.
    let config = DkimConfig::new(
        selector.to_string(),
        domain.to_string(),
        key,
        headers,
        DkimCanonicalization { header: DkimCanonicalizationType::Relaxed, body: DkimCanonicalizationType::Relaxed },
    );
    message.sign(&config);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_with_a_generated_key() {
        let (private, public) = generate().unwrap();
        assert!(private.starts_with("-----BEGIN RSA PRIVATE KEY-----"));
        assert!(dns_value(&public).starts_with("v=DKIM1; k=rsa; p=MIIB"));
        let mut m = Message::builder()
            .from("a@example.com".parse().unwrap())
            .to("b@example.org".parse().unwrap())
            .subject("hi")
            .body("hello".to_string())
            .unwrap();
        sign(&mut m, "example.com", "selfmail", &private).unwrap();
        let out = String::from_utf8(m.formatted()).unwrap();
        assert!(out.contains("DKIM-Signature: v=1; a=rsa-sha256; d=example.com; s=selfmail;"), "{out}");
    }

    /// The real proof: a full message as the queue builds it (HTML + text +
    /// attachment + List-Unsubscribe), signed here, verified by an independent
    /// DKIM implementation against the DNS record we tell people to publish.
    #[tokio::test]
    async fn verifies_with_an_independent_implementation() {
        use mail_auth::{
            common::{parse::TxtRecordParser, verify::DomainKey}, AuthenticatedMessage, DkimResult,
            MessageAuthenticator, Parameters, ResolverCache, Txt,
        };
        use std::{borrow::Borrow, collections::HashMap, hash::Hash, sync::Mutex};

        struct Dns(Mutex<HashMap<String, Txt>>);
        impl ResolverCache<String, Txt> for Dns {
            fn get<Q>(&self, k: &Q) -> Option<Txt>
            where
                String: Borrow<Q>,
                Q: Hash + Eq + ?Sized,
            {
                self.0.lock().unwrap().get(k).cloned()
            }
            fn remove<Q>(&self, k: &Q) -> Option<Txt>
            where
                String: Borrow<Q>,
                Q: Hash + Eq + ?Sized,
            {
                self.0.lock().unwrap().remove(k)
            }
            fn insert(&self, k: String, v: Txt, _: std::time::Instant) {
                self.0.lock().unwrap().insert(k, v);
            }
        }

        let (private, public) = generate().unwrap();
        let record = dns_value(&public);
        let dns = Dns(Mutex::new(HashMap::new()));
        for name in ["selfmail._domainkey.example.com.", "selfmail._domainkey.example.com"] {
            dns.0.lock().unwrap().insert(name.into(), DomainKey::parse(record.as_bytes()).unwrap().into());
        }

        let row = crate::emails::EmailRow {
            id: 1,
            api_key_id: None,
            broadcast_id: None,
            contact_id: None,
            from_addr: "Shop <shop@example.com>".into(),
            to_addrs: r#"["Ada <ada@example.org>"]"#.into(),
            cc_addrs: "[]".into(),
            bcc_addrs: r#"["hidden@example.net"]"#.into(),
            reply_to: r#"["help@example.com"]"#.into(),
            subject: "Your order — ünïcode ✓".into(),
            payload: None,
            tags: "[]".into(),
            message_id: None,
            status: "queued".into(),
            detail: None,
            attempts: 0,
            pending_rcpts: None,
            next_attempt_at: String::new(),
            scheduled_at: None,
            track_opens: false,
            track_clicks: false,
            opens: 0,
            clicks: 0,
            created_at: String::new(),
            sent_at: None,
        };
        let payload = crate::emails::Payload {
            text: None,
            html: Some("<p>Thanks, <b>Ada</b>.</p>\n.leading dot line\n".into()),
            headers: vec![("X-Campaign".into(), "winter".into())],
            attachments: vec![crate::emails::Attachment {
                filename: "receipt.txt".into(),
                content: "aGVsbG8gd29ybGQ=".into(),
                content_type: Some("text/plain".into()),
            }],
        };
        let unsub = vec![
            ("List-Unsubscribe".to_string(), "<https://mail.example.com/u/1/abc>".to_string()),
            ("List-Unsubscribe-Post".to_string(), "List-Unsubscribe=One-Click".to_string()),
        ];
        let mut m = crate::emails::build_message(&row, &payload, payload.html.as_deref(), "<1.x@example.com>", &unsub)
            .unwrap();
        sign(&mut m, "example.com", "selfmail", &private).unwrap();
        let raw = m.formatted();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("hidden@example.net"), "Bcc must not appear in headers");
        assert!(text.contains("list-unsubscribe") || text.contains("List-Unsubscribe"));

        let auth = MessageAuthenticator::new_cloudflare().unwrap();
        let msg = AuthenticatedMessage::parse(&raw).unwrap();
        let results = auth.verify_dkim(Parameters::new(&msg).with_txt_cache(&dns)).await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].result(), &DkimResult::Pass, "{text}");
    }
}
