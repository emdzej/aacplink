//! Drives a full head-unit session against a simulated phone: version exchange, TLS with a
//! client certificate the "phone" verifies against its CA, service discovery, channel
//! open, video and audio streaming with acks, ping, touch input and bye-bye.

use std::{
    io::{Read, Write},
    sync::Arc,
};

use aacplink_aa::{
    AudioStream, Event, HeadUnit, HeadUnitConfig, Identity, Touch,
    frame::{FrameReader, Message, Reassembler, encode_message},
    headunit::ch,
    proto::{self, id},
};
use prost::Message as _;
use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use rustls::{
    RootCertStore, ServerConfig, ServerConnection,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
    server::WebPkiClientVerifier,
};

struct Phone {
    tls: ServerConnection,
    reader: FrameReader,
    asm: Reassembler,
}

impl Phone {
    /// Returns the phone and the head-unit identity its CA signed.
    fn new() -> (Self, Identity) {
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let issuer = Issuer::new(ca_params, ca_key);

        let hu_key = KeyPair::generate().unwrap();
        let mut hu_params = CertificateParams::new(vec!["head-unit".to_string()]).unwrap();
        hu_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let hu_cert = hu_params.signed_by(&hu_key, &issuer).unwrap();
        let identity = Identity {
            chain: vec![hu_cert.der().clone()],
            key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(hu_key.serialize_der())),
        };

        let phone_key = KeyPair::generate().unwrap();
        let phone_cert = CertificateParams::new(vec!["phone".to_string()])
            .unwrap()
            .self_signed(&phone_key)
            .unwrap();

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut roots = RootCertStore::empty();
        roots.add(ca_cert.der().clone()).unwrap();
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .unwrap();
        let config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_client_cert_verifier(verifier)
            .with_single_cert(
                vec![phone_cert.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(phone_key.serialize_der())),
            )
            .unwrap();
        let phone = Self {
            tls: ServerConnection::new(Arc::new(config)).unwrap(),
            reader: FrameReader::default(),
            asm: Reassembler::default(),
        };
        (phone, identity)
    }

    fn take_tls(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while self.tls.wants_write() {
            self.tls.write_tls(&mut out).unwrap();
        }
        out
    }

    fn feed_tls(&mut self, mut data: &[u8]) -> Vec<u8> {
        while !data.is_empty() {
            self.tls.read_tls(&mut data).unwrap();
            self.tls.process_new_packets().unwrap();
        }
        let mut plain = Vec::new();
        let _ = self.tls.reader().read_to_end(&mut plain);
        plain
    }

    /// Decode everything the head unit sent.
    fn recv(&mut self, hu: &mut HeadUnit) -> Vec<Message> {
        self.reader.push(&hu.take_outgoing());
        let mut out = Vec::new();
        while let Some(f) = self.reader.next_frame() {
            let plain = if f.header.encrypted() {
                self.feed_tls(&f.payload)
            } else {
                f.payload
            };
            if let Some(m) = self.asm.push(&f.header, plain) {
                out.push(m);
            }
        }
        out
    }

    fn send_plain(&mut self, hu: &mut HeadUnit, id: u16, body: &[u8]) {
        hu.receive(&encode_message(0, false, false, id, body, |c| c.to_vec()))
            .unwrap();
    }

    fn send(&mut self, hu: &mut HeadUnit, channel: u8, control: bool, id: u16, body: &[u8]) {
        let tls = &mut self.tls;
        let wire = encode_message(channel, control, true, id, body, |c| {
            tls.writer().write_all(c).unwrap();
            let mut out = Vec::new();
            while tls.wants_write() {
                tls.write_tls(&mut out).unwrap();
            }
            out
        });
        hu.receive(&wire).unwrap();
    }
}

fn find(msgs: &[Message], channel: u8, id: u16) -> &Message {
    msgs.iter()
        .find(|m| m.channel == channel && m.id == id)
        .unwrap_or_else(|| panic!("no message {id:#x} on channel {channel} in {msgs:?}"))
}

#[test]
fn full_session_against_simulated_phone() {
    let (mut phone, identity) = Phone::new();
    let mut hu = HeadUnit::new(HeadUnitConfig {
        video_height: 720,
        fps60: false,
        dpi: 160,
        name: "test car".into(),
        night: false,
        identity,
    })
    .unwrap();

    // 1. Version.
    hu.start();
    let m = phone.recv(&mut hu);
    let v = find(&m, 0, id::VERSION_REQUEST);
    assert_eq!(v.body, [0, 1, 0, 6]);
    phone.send_plain(&mut hu, id::VERSION_RESPONSE, &[0, 1, 0, 6, 0, 0]);

    // 2. TLS: shuttle handshake records until the head unit reports auth complete.
    let mut authed = false;
    for _ in 0..10 {
        let msgs = phone.recv(&mut hu);
        for m in &msgs {
            match m.id {
                id::ENCAPSULATED_SSL => {
                    phone.feed_tls(&m.body);
                }
                id::AUTH_COMPLETE => {
                    let r = proto::AuthResponse::decode(m.body.as_slice()).unwrap();
                    assert_eq!(r.status, 0);
                    authed = true;
                }
                other => panic!("unexpected {other} during handshake"),
            }
        }
        if authed {
            break;
        }
        let hs = phone.take_tls();
        if !hs.is_empty() {
            phone.send_plain(&mut hu, id::ENCAPSULATED_SSL, &hs);
        }
    }
    assert!(authed, "TLS handshake did not finish");
    assert!(!phone.tls.is_handshaking());
    assert!(
        phone.tls.peer_certificates().is_some(),
        "phone must have verified the head-unit certificate"
    );
    assert!(matches!(hu.events().next(), Some(Event::Authenticated)));

    // 3. Service discovery.
    let sdr = proto::ServiceDiscoveryRequest {
        label_text: None,
        device_name: Some("Pixel".into()),
    };
    phone.send(
        &mut hu,
        0,
        false,
        id::SERVICE_DISCOVERY_REQUEST,
        &sdr.encode_to_vec(),
    );
    let m = phone.recv(&mut hu);
    let resp = proto::ServiceDiscoveryResponse::decode(
        find(&m, 0, id::SERVICE_DISCOVERY_RESPONSE).body.as_slice(),
    )
    .unwrap();
    let video = resp
        .services
        .iter()
        .find(|s| s.id == ch::VIDEO as i32)
        .and_then(|s| s.media_sink.as_ref())
        .expect("video service");
    assert_eq!(
        video.video_configs[0].codec_resolution,
        Some(proto::resolution::R1280X720)
    );
    let input = resp
        .services
        .iter()
        .find_map(|s| s.input_source.as_ref())
        .expect("input service");
    assert_eq!(
        (input.touchscreen[0].width, input.touchscreen[0].height),
        (1280, 720)
    );
    assert!(
        resp.services.iter().any(|s| s.media_source.is_some()),
        "microphone"
    );
    assert!(matches!(
        hu.events().next(),
        Some(Event::Connected { phone: Some(p) }) if p == "Pixel"
    ));

    // 4. Open the video channel.
    let open = proto::ChannelOpenRequest {
        priority: 0,
        service_id: ch::VIDEO as i32,
    };
    phone.send(
        &mut hu,
        ch::VIDEO,
        true,
        id::CHANNEL_OPEN_REQUEST,
        &open.encode_to_vec(),
    );
    let m = phone.recv(&mut hu);
    let r = find(&m, ch::VIDEO, id::CHANNEL_OPEN_RESPONSE);
    assert!(r.control);
    assert_eq!(
        proto::StatusResponse::decode(r.body.as_slice())
            .unwrap()
            .status,
        0
    );

    // 5. Setup → config + video focus.
    let setup = proto::MediaSetup {
        codec: proto::codec::VIDEO_H264_BP,
    };
    phone.send(
        &mut hu,
        ch::VIDEO,
        false,
        id::MEDIA_SETUP,
        &setup.encode_to_vec(),
    );
    let m = phone.recv(&mut hu);
    let cfg =
        proto::MediaConfig::decode(find(&m, ch::VIDEO, id::MEDIA_CONFIG).body.as_slice()).unwrap();
    assert_eq!(cfg.status, 2);
    find(&m, ch::VIDEO, id::VIDEO_FOCUS_NOTIFICATION);

    // 6. Start, codec config, then a 40 kB frame (spans three AA frames).
    let start = proto::MediaStart {
        session_id: 7,
        configuration_index: 0,
    };
    phone.send(
        &mut hu,
        ch::VIDEO,
        false,
        id::MEDIA_START,
        &start.encode_to_vec(),
    );
    let sps = [0u8, 0, 0, 1, 0x67, 0x42];
    phone.send(&mut hu, ch::VIDEO, false, id::MEDIA_CODEC_CONFIG, &sps);
    let mut data = 123u64.to_be_bytes().to_vec();
    let frame: Vec<u8> = (0..40_000).map(|i| (i % 251) as u8).collect();
    data.extend_from_slice(&frame);
    phone.send(&mut hu, ch::VIDEO, false, id::MEDIA_DATA, &data);

    let ev: Vec<Event> = hu.events().collect();
    let videos: Vec<&Vec<u8>> = ev
        .iter()
        .filter_map(|e| match e {
            Event::Video(v) => Some(v),
            _ => None,
        })
        .collect();
    assert_eq!(videos.len(), 2);
    assert_eq!(videos[0].as_slice(), sps);
    assert_eq!(videos[1], &frame);
    let m = phone.recv(&mut hu);
    let acks: Vec<_> = m
        .iter()
        .filter(|m| m.id == id::MEDIA_ACK)
        .map(|m| proto::MediaAck::decode(m.body.as_slice()).unwrap())
        .collect();
    assert_eq!(acks.len(), 2);
    assert!(acks.iter().all(|a| a.session_id == 7));

    // 7. Media audio.
    let setup = proto::MediaSetup {
        codec: proto::codec::AUDIO_PCM,
    };
    phone.send(
        &mut hu,
        ch::MEDIA_AUDIO,
        false,
        id::MEDIA_SETUP,
        &setup.encode_to_vec(),
    );
    let mut pcm = 0u64.to_be_bytes().to_vec();
    for s in [1i16, -2, 300, -400] {
        pcm.extend_from_slice(&s.to_le_bytes());
    }
    phone.send(&mut hu, ch::MEDIA_AUDIO, false, id::MEDIA_DATA, &pcm);
    let ev: Vec<Event> = hu.events().collect();
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Audio { stream: AudioStream::Media, pcm } if pcm == &[1, -2, 300, -400]
    )));
    phone.recv(&mut hu);

    // 8. Ping from the phone is echoed.
    let ping = proto::PingRequest { timestamp: 42 };
    phone.send(&mut hu, 0, false, id::PING_REQUEST, &ping.encode_to_vec());
    let m = phone.recv(&mut hu);
    let p = proto::PingRequest::decode(find(&m, 0, id::PING_RESPONSE).body.as_slice()).unwrap();
    assert_eq!(p.timestamp, 42);

    // 9. Touch from the car, in video pixels.
    hu.touch(Touch::Down, 0.5, 1.0);
    let m = phone.recv(&mut hu);
    let r =
        proto::InputReport::decode(find(&m, ch::INPUT, id::INPUT_REPORT).body.as_slice()).unwrap();
    let t = r.touch_event.unwrap();
    assert_eq!((t.pointer_data[0].x, t.pointer_data[0].y), (639, 719));
    assert_eq!(t.action, Some(proto::pointer_action::DOWN));

    // 10. Microphone opens on request; samples flow as media data.
    let req = proto::MicrophoneRequest {
        open: true,
        max_unacked: None,
    };
    phone.send(
        &mut hu,
        ch::MICROPHONE,
        false,
        id::MICROPHONE_REQUEST,
        &req.encode_to_vec(),
    );
    assert!(hu.events().any(|e| matches!(e, Event::Microphone(true))));
    hu.microphone(&[5, 6]);
    let m = phone.recv(&mut hu);
    let d = find(&m, ch::MICROPHONE, id::MEDIA_DATA);
    assert_eq!(&d.body[8..], &[5, 0, 6, 0]);

    // 11. Bye-bye.
    let bye = proto::ByeByeRequest { reason: 1 };
    phone.send(&mut hu, 0, false, id::BYEBYE_REQUEST, &bye.encode_to_vec());
    assert!(hu.events().any(|e| matches!(e, Event::ByeBye)));
    find(&phone.recv(&mut hu), 0, id::BYEBYE_RESPONSE);
}

#[test]
fn rejects_untrusted_certificate() {
    // A phone whose CA did not sign our certificate must fail the handshake.
    let (mut phone, _) = Phone::new();
    let (_, other_identity) = Phone::new();
    let mut hu = HeadUnit::new(HeadUnitConfig {
        video_height: 480,
        fps60: false,
        dpi: 140,
        name: "x".into(),
        night: false,
        identity: other_identity,
    })
    .unwrap();
    hu.start();
    phone.recv(&mut hu);
    phone.send_plain(&mut hu, id::VERSION_RESPONSE, &[0, 1, 0, 6, 0, 0]);
    let mut failed = false;
    for _ in 0..10 {
        for m in phone.recv(&mut hu) {
            assert_ne!(m.id, id::AUTH_COMPLETE);
            let mut data = m.body.as_slice();
            while !data.is_empty() {
                phone.tls.read_tls(&mut data).unwrap();
                if phone.tls.process_new_packets().is_err() {
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            break;
        }
        let hs = phone.take_tls();
        if !hs.is_empty() {
            phone.send_plain(&mut hu, id::ENCAPSULATED_SSL, &hs);
        }
    }
    assert!(failed, "phone accepted a certificate from the wrong CA");
}
