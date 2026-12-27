//! Tests for Web Push VAPID signing, subscriptions, and encryption.

use super::*;
use crate::apns::Notice;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

/// A subscription, read as `web_push_subscribe` carries it.
fn parse_subscription(value: &serde_json::Value) -> Result<Subscription> {
    Subscription::parse(&serde_json::from_value(value.clone())?)
}

/// A browser's side: its key pair and secret, and decryption by the RFC.
pub(crate) struct Browser {
    pub(crate) private: agreement::EphemeralPrivateKey,
    pub(crate) subscription: Subscription,
}

pub(crate) fn browser(endpoint: &str) -> Browser {
    let rng = SystemRandom::new();
    let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
    let public = private.compute_public_key().unwrap();
    let mut auth = [0u8; 16];
    rng.fill(&mut auth).unwrap();
    Browser {
        subscription: Subscription {
            endpoint: endpoint.into(),
            p256dh: URL_SAFE_NO_PAD.encode(public.as_ref()),
            auth: URL_SAFE_NO_PAD.encode(auth),
            key: None,
        },
        private,
    }
}

pub(crate) fn decrypt(browser: Browser, body: &[u8]) -> Vec<u8> {
    let (salt, rest) = body.split_at(16);
    assert_eq!(&rest[..4], &RECORD_SIZE.to_be_bytes());
    let id_len = rest[4] as usize;
    let (sender, record) = rest[5..].split_at(id_len);
    let ua = decode(&browser.subscription.p256dh).unwrap();
    let auth = decode(&browser.subscription.auth).unwrap();
    let shared = agreement::agree_ephemeral(
        browser.private,
        &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, sender),
        |secret| secret.to_vec(),
    )
    .unwrap();
    let ikm = hkdf(&auth, &shared, &[b"WebPush: info\0", &ua, sender], 32).unwrap();
    let cek = hkdf(salt, &ikm, &[b"Content-Encoding: aes128gcm\0"], 16).unwrap();
    let nonce = hkdf(salt, &ikm, &[b"Content-Encoding: nonce\0"], 12).unwrap();
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).unwrap());
    let mut record = record.to_vec();
    let plain = key
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(&nonce).unwrap(),
            aead::Aad::empty(),
            &mut record,
        )
        .unwrap();
    assert_eq!(plain.last(), Some(&2), "the last record's delimiter");
    plain[..plain.len() - 1].to_vec()
}

fn notice(body: &str) -> Notice {
    Notice {
        title: "Build".into(),
        body: body.into(),
        topic: Some("42".into()),
        fleet_key: None,
        worker: None,
        question: false,
        flagged: false,
        badge: 3,
        sound: None,
        except: Vec::new(),
        mention: None,
        subtitle: None,
        message: None,
        clear: Vec::new(),
        quiet: false,
    }
}

#[test]
fn encrypts_for_the_browser_alone() {
    let browser = browser("https://push.example/send/abc");
    let subscription = browser.subscription.clone();
    let sealed = encrypt(&subscription, b"{\"hello\":1}").unwrap();
    assert_eq!(sealed.len(), 16 + 4 + 1 + 65 + 11 + 1 + 16);
    assert_eq!(decrypt(browser, &sealed), b"{\"hello\":1}");
    // Each notice has its own salt and key.
    assert_ne!(
        encrypt(&subscription, b"x").unwrap()[..86],
        encrypt(&subscription, b"x").unwrap()[..86]
    );
    assert!(encrypt(&subscription, &[b'x'; MAX_PLAINTEXT + 1]).is_err());
}

#[test]
fn payload_words_notices_as_apns_does() {
    let shown: serde_json::Value = serde_json::from_str(&payload(true, &notice("Done."))).unwrap();
    assert_eq!(
        shown,
        json!({"title":"Build","subtitle":null,"body":"Done.","topic":"42","fleet_key":null,"message":null,"question":false,"alert":null,"rings":false,"badge":3})
    );
    let hidden: serde_json::Value =
        serde_json::from_str(&payload(false, &notice("Done."))).unwrap();
    assert_eq!(hidden["body"], "New message");
    let mut keyed = notice("Done.");
    keyed.fleet_key = Some("0123456789abcdef0123456789abcdef".into());
    let keyed: serde_json::Value = serde_json::from_str(&payload(true, &keyed)).unwrap();
    assert_eq!(keyed["fleet_key"], "0123456789abcdef0123456789abcdef");
    let mut question = notice("Which one?");
    question.question = true;
    let hidden: serde_json::Value = serde_json::from_str(&payload(false, &question)).unwrap();
    assert_eq!(hidden["body"], "Question waiting");
    let mut alert = notice("Start set 3");
    alert.sound = Some(crate::app_wire::AlertSound::Bell);
    let shown: serde_json::Value = serde_json::from_str(&payload(true, &alert)).unwrap();
    assert_eq!(shown["alert"], "bell");
    let mut flagged = notice("The release is blocked.");
    flagged.flagged = true;
    let shown: serde_json::Value = serde_json::from_str(&payload(true, &flagged)).unwrap();
    assert_eq!(shown["rings"], true);
    let long: serde_json::Value =
        serde_json::from_str(&payload(true, &notice(&"a".repeat(400)))).unwrap();
    assert_eq!(long["body"].as_str().unwrap().chars().count(), 151);
}

#[test]
fn subscriptions_and_settings_are_checked() {
    let good = browser("https://fcm.googleapis.com/fcm/send/x").subscription;
    let value = json!({"endpoint": good.endpoint, "expirationTime": null,
                           "keys": {"p256dh": good.p256dh, "auth": good.auth}});
    assert_eq!(parse_subscription(&value).unwrap(), good);
    for endpoint in [
        "http://push.example/x",
        "https://",
        "ftp://push.example/x",
        "https://push.example/a b",
        "http://127.0.0.2:80/x",
    ] {
        let mut bad = value.clone();
        bad["endpoint"] = json!(endpoint);
        assert!(parse_subscription(&bad).is_err(), "{endpoint}");
    }
    assert!(parse_subscription(&json!({"endpoint":"http://127.0.0.1:9/x","keys":{"p256dh":good.p256dh,"auth":good.auth}})).is_ok());
    let mut bad = value.clone();
    bad["keys"]["auth"] = json!("AAAA");
    assert!(parse_subscription(&bad).is_err());
    let mut bad = value;
    bad["keys"]["p256dh"] = json!(good.auth);
    assert!(parse_subscription(&bad).is_err());

    assert_eq!(
        audience("https://push.example:8443/send/x?y"),
        "https://push.example:8443"
    );
    let defaults = WebPushSettings::default();
    assert_eq!(
        subject(&defaults, "wss://box.tail.ts.net/v1"),
        "https://box.tail.ts.net"
    );
    assert!(validate(&defaults).is_ok());
    for (value, ok) in [
        ("mailto:me@x.dev", true),
        ("https://x.dev", true),
        ("me@x.dev", false),
    ] {
        let settings = WebPushSettings {
            subject: Some(value.into()),
            ..WebPushSettings::default()
        };
        assert_eq!(validate(&settings).is_ok(), ok, "{value}");
    }
}

#[test]
fn keeps_one_private_key() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let first = Vapid::load_or_create(dir.path()).unwrap();
    let again = Vapid::load_or_create(dir.path()).unwrap();
    assert_eq!(first.public_key(), again.public_key());
    assert_eq!(decode(&first.public_key()).unwrap().len(), 65);
    let mode = fs::metadata(dir.path().join(KEY_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    fs::write(dir.path().join(KEY_FILE), b"{}").unwrap();
    assert!(Vapid::load_or_create(dir.path()).is_err());
}

/// A push service on loopback: answers each request with the next status
/// and keeps what it got.
pub(crate) type Request = (Vec<(String, String)>, Vec<u8>);

pub(crate) fn stand_in(statuses: Vec<u16>) -> (String, Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/push/abc", listener.local_addr().unwrap());
    let (sender, receiver) = sync_channel(16);
    thread::spawn(move || {
        for (stream, status) in listener.incoming().zip(statuses) {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(": ") {
                    headers.push((name.to_ascii_lowercase(), value.to_owned()));
                } else {
                    headers.push((":request".into(), line.to_owned()));
                }
            }
            let length: usize = headers
                .iter()
                .find(|(name, _)| name == "content-length")
                .map_or(0, |(_, value)| value.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            sender.send((headers, body)).unwrap();
        }
    });
    (endpoint, receiver)
}

fn device(id: &str, subscription: Subscription) -> crate::app_devices::Device {
    crate::app_devices::Device {
        id: id.into(),
        name: id.into(),
        token_sha256: "0".repeat(64),
        created_ms: 0,
        last_seen_ms: 0,
        push: None,
        web_push: Some(subscription),
        live: None,
    }
}

#[test]
fn delivers_signed_encrypted_notices_and_forgets_gone_browsers() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    fs::create_dir(&state).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vapid = Arc::new(Vapid::load_or_create(&state).unwrap());
    let store = crate::app_devices::Store::new(state.clone());
    let (endpoint, received) = stand_in(vec![201, 410, 201]);
    let reading = browser(&endpoint);
    let watching = browser(&endpoint.replace("abc", "watching"));
    store
        .update(|devices| {
            devices
                .devices
                .push(device("phone", reading.subscription.clone()));
            devices
                .devices
                .push(device("desk", watching.subscription.clone()));
            Ok(())
        })
        .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let sender = start(
        WebPushSettings::default(),
        "mailto:owner@x.dev".into(),
        vapid.clone(),
        store.clone(),
        stop.clone(),
    )
    .unwrap();
    let mut question = notice("Which one?");
    question.question = true;
    question.except = vec!["desk".into()];
    sender.send(question.clone()).unwrap();
    let (headers, body) = received.recv_timeout(Duration::from_secs(10)).unwrap();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    assert_eq!(header(":request"), "POST /push/abc HTTP/1.1");
    assert_eq!(header("content-encoding"), "aes128gcm");
    assert_eq!(header("ttl"), TTL_SECONDS.to_string());
    assert_eq!(header("urgency"), "high");
    // The token is ours, for this service, and the key is the one browsers subscribed with.
    let authorization = header("authorization");
    let (token, key) = authorization
        .strip_prefix("vapid t=")
        .unwrap()
        .split_once(", k=")
        .unwrap();
    assert_eq!(key, vapid.public_key());
    let (message, signature) = token.rsplit_once('.').unwrap();
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, decode(key).unwrap())
        .verify(message.as_bytes(), &decode(signature).unwrap())
        .unwrap();
    let claims: serde_json::Value =
        serde_json::from_slice(&decode(message.split('.').nth(1).unwrap()).unwrap()).unwrap();
    assert_eq!(claims["aud"], audience(&endpoint));
    assert_eq!(claims["sub"], "mailto:owner@x.dev");
    assert!(claims["exp"].as_i64().unwrap() > crate::app_devices::now_ms() / 1000);
    let shown: serde_json::Value = serde_json::from_slice(&decrypt(reading, &body)).unwrap();
    assert_eq!(
        shown,
        serde_json::from_str::<serde_json::Value>(&payload(true, &question)).unwrap()
    );

    // The service says the browser is gone: its subscription goes, the device stays.
    sender.send(notice("Done.")).unwrap();
    received.recv_timeout(Duration::from_secs(10)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let devices = store.read().unwrap();
        let phone = devices.devices.iter().find(|d| d.id == "phone").unwrap();
        if phone.web_push.is_none() {
            assert!(
                devices
                    .devices
                    .iter()
                    .any(|d| d.id == "desk" && d.web_push.is_some())
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the gone subscription stayed"
        );
        thread::sleep(Duration::from_millis(20));
    }
    stop.store(true, Ordering::Release);
}

#[test]
fn pushes_only_with_the_key_a_subscription_was_made_with_and_quiet_only_where_the_coordinator_cannot()
 {
    let mut subscription = browser("https://push.example/1").subscription;
    // No key named: made with this app's.
    assert!(signs("mine", &subscription, false, None));
    subscription.key = Some("theirs".into());
    assert!(!signs("mine", &subscription, false, None));
    subscription.key = Some("mine".into());
    // Linked: the coordinator's app pushes, unless it holds another key.
    assert!(!signs("mine", &subscription, true, None));
    assert!(!signs("mine", &subscription, true, Some("mine")));
    assert!(signs("mine", &subscription, true, Some("coordinator")));
}
