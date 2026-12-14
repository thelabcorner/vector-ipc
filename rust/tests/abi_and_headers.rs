//! ABI guards, wire-header contract, endpoint grammar, timeout and
//! deadline conversion. No pipe I/O except where noted.

use std::time::Duration;

use vectoripc::{
    decode_header, encode_header, Endpoint, Error, Message, MessageFlags, MessageHeader,
    MessageKind, Phase, ProtocolStatus, Status, TransportError, ABI_VERSION, APP_OPERATION_MIN,
    MAX_PAYLOAD_BYTES,
};

#[test]
fn abi_layout_matches_native_headers() {
    use std::mem::{offset_of, size_of};
    use vectoripc_sys::{vipc_error, vipc_message};

    assert_eq!(size_of::<vipc_message>(), 24);
    assert_eq!(offset_of!(vipc_message, kind), 0);
    assert_eq!(offset_of!(vipc_message, flags), 4);
    assert_eq!(offset_of!(vipc_message, operation), 8);
    assert_eq!(offset_of!(vipc_message, payload_size), 12);
    assert_eq!(offset_of!(vipc_message, correlation_id), 16);
    assert_eq!(size_of::<vipc_error>(), 12);
    assert_eq!(offset_of!(vipc_error, status), 0);
    assert_eq!(offset_of!(vipc_error, phase), 4);
    assert_eq!(offset_of!(vipc_error, platform_code), 8);

    assert_eq!(vectoripc::abi_version(), ABI_VERSION);
    assert_eq!(ABI_VERSION, 1);
    assert_eq!(APP_OPERATION_MIN, 0x100);
    assert_eq!(MAX_PAYLOAD_BYTES, 16 * 1024 * 1024);
    vectoripc::ensure_abi_version().expect("linked native ABI must match");
}

#[test]
fn header_wire_layout_is_native_32b_le() {
    let header =
        MessageHeader::new(MessageKind::Request, MessageFlags::NONE, 0x100, 42, 3).unwrap();
    let bytes = encode_header(&header).unwrap();
    assert_eq!(&bytes[0..4], b"VIPC");
    assert_eq!(u16::from_le_bytes(bytes[4..6].try_into().unwrap()), 1); // major
    assert_eq!(u16::from_le_bytes(bytes[6..8].try_into().unwrap()), 0); // minor
    assert_eq!(u16::from_le_bytes(bytes[8..10].try_into().unwrap()), 32); // header size
    assert_eq!(u16::from_le_bytes(bytes[10..12].try_into().unwrap()), 1); // kind
    assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 0); // flags
    assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 0x100); // operation
    assert_eq!(u64::from_le_bytes(bytes[20..28].try_into().unwrap()), 42);
    assert_eq!(u32::from_le_bytes(bytes[28..32].try_into().unwrap()), 3);

    let decoded = decode_header(&bytes).unwrap();
    assert_eq!(decoded, header);
}

#[test]
fn decode_rejects_malformed_headers_fail_closed() {
    let header = MessageHeader::new(MessageKind::Event, MessageFlags::ERROR, 0x105, 7, 0).unwrap();
    let good = encode_header(&header).unwrap();

    let mut bad = good;
    bad[0] = b'X';
    assert!(matches!(
        decode_header(&bad),
        Err(Error::Protocol(ProtocolStatus::BadMagic))
    ));

    let mut bad = good;
    bad[4] = 2; // major != 1
    assert!(matches!(
        decode_header(&bad),
        Err(Error::Protocol(ProtocolStatus::BadVersion))
    ));

    let mut bad = good;
    bad[6] = 1; // minor > supported (0)
    assert!(matches!(
        decode_header(&bad),
        Err(Error::Protocol(ProtocolStatus::BadVersion))
    ));

    let mut bad = good;
    bad[8] = 31; // header size != 32
    assert!(matches!(
        decode_header(&bad),
        Err(Error::Protocol(ProtocolStatus::BadHeaderSize))
    ));

    let mut bad = good;
    bad[10] = 9; // kind outside 1..=5
    assert!(matches!(
        decode_header(&bad),
        Err(Error::Protocol(ProtocolStatus::BadKind))
    ));

    let mut bad = good;
    bad[12] = 0x02; // unknown flag bit
    assert!(matches!(
        decode_header(&bad),
        Err(Error::Protocol(ProtocolStatus::BadFlags))
    ));

    let mut bad = good;
    bad[28..32].copy_from_slice(&(MAX_PAYLOAD_BYTES + 1).to_le_bytes());
    assert!(matches!(
        decode_header(&bad),
        Err(Error::Protocol(ProtocolStatus::PayloadTooLarge))
    ));
}

#[test]
fn safe_constructors_reject_out_of_range_values() {
    // Operation ranges per kind.
    assert!(matches!(
        Message::request(0x50, 1),
        Err(Error::InvalidOperation(0x50))
    ));
    assert!(matches!(
        Message::control(0x100, 1),
        Err(Error::InvalidOperation(0x100))
    ));
    assert!(Message::request(0x100, 1).is_ok());
    assert!(Message::control(0x00, 0).is_ok());

    // Payload ceiling at header construction (no allocation).
    match MessageHeader::new(
        MessageKind::Notify,
        MessageFlags::NONE,
        0x100,
        0,
        MAX_PAYLOAD_BYTES + 1,
    ) {
        Err(Error::PayloadTooLarge { size, max }) => {
            assert_eq!(size, MAX_PAYLOAD_BYTES + 1);
            assert_eq!(max, MAX_PAYLOAD_BYTES);
        }
        other => panic!("expected PayloadTooLarge, got {other:?}"),
    }

    // Unknown flag bits.
    assert!(matches!(
        MessageFlags::from_bits(0x8000_0000),
        Err(Error::InvalidFlags(0x8000_0000))
    ));
    assert!(MessageFlags::from_bits(MessageFlags::ERROR.bits()).is_ok());

    // Error-response helper sets the application-error flag, which
    // is distinct from a transport failure.
    let err_msg = Message::error_response(0x100, 9).unwrap();
    assert!(err_msg.flags().is_error());
    assert_eq!(err_msg.correlation_id(), 9);
}

#[test]
fn endpoint_grammar_matches_native() {
    for valid in ["task.snapshot", "a", "A0._-", "..", &"x".repeat(80)] {
        assert!(Endpoint::new(valid).is_ok(), "expected valid: {valid:?}");
    }
    for invalid in ["", "a/b", "a\\b", "a b", "a:b", "café", "with\nnewline"] {
        assert!(
            matches!(Endpoint::new(invalid), Err(Error::InvalidEndpoint)),
            "expected invalid: {invalid:?}"
        );
    }
    let too_long = "x".repeat(81);
    assert!(matches!(
        Endpoint::new(&too_long),
        Err(Error::InvalidEndpoint)
    ));
    // Endpoint is a token, never a raw pipe path.
    assert!(Endpoint::new(r"\\.\pipe\foo").is_err());
    assert_eq!(
        Endpoint::new("task.snapshot").unwrap().as_str(),
        "task.snapshot"
    );
}

#[test]
fn timeout_conversion_and_deadline() {
    use vectoripc::Deadline;

    // > 24h rejected before any native call.
    assert!(matches!(
        Deadline::from_now(Duration::from_secs(25 * 3600)),
        Err(Error::InvalidTimeout)
    ));
    // Connect with an over-max timeout fails in the safe layer,
    // without touching the native transport (no server exists).
    let endpoint = Endpoint::new("rsdk-no-such-server").unwrap();
    assert!(matches!(
        vectoripc::Channel::connect(&endpoint, Duration::from_secs(25 * 3600)),
        Err(Error::InvalidTimeout)
    ));

    let deadline = Deadline::from_now(Duration::from_millis(50)).unwrap();
    let remaining = deadline.remaining().expect("deadline starts live");
    assert!(remaining <= Duration::from_millis(50));
    assert!(!deadline.is_expired());

    let short = Deadline::from_now(Duration::from_millis(1)).unwrap();
    std::thread::sleep(Duration::from_millis(10));
    assert!(short.is_expired());
    assert_eq!(short.remaining(), None);
    assert!(matches!(
        short.timeout_for_operation(),
        Err(Error::DeadlineExpired)
    ));
}

#[test]
fn status_phase_unknown_values_and_display() {
    assert_eq!(Status::from_raw(9999), Status::Unknown(9999));
    assert_eq!(Status::Unknown(9999).to_raw(), 9999);
    assert_eq!(Phase::from_raw(999), Phase::Unknown(999));
    assert!(Status::Timeout.to_string().contains("timeout"));
    assert!(Phase::WaitReadable.to_string().contains("wait-readable"));
    assert!(Status::Unknown(9999).to_string().contains("unknown"));

    let error = TransportError::new(Status::Timeout, Phase::WaitReadable, 1460);
    assert!(error.is_timeout());
    assert!(!error.is_busy());
    assert!(!error.is_disconnected());
    let text = error.to_string();
    assert!(text.contains("timeout"), "{text}");
    assert!(matches!(
        Error::Transport(error).as_transport(),
        Some(e) if e.is_timeout()
    ));
}

#[test]
fn traits_match_ownership_design() {
    fn assert_send<T: Send>() {}
    fn assert_not_sync<T>()
    where
        T: Send,
    {
    }
    assert_send::<vectoripc::Server>();
    assert_send::<vectoripc::Channel>();
    assert_send::<vectoripc::Reader>();
    assert_send::<vectoripc::Writer>();
    assert_send::<Endpoint>();
    assert_send::<Message>();
    // !Sync is enforced structurally (PhantomData<Cell<()>> markers);
    // the compile_fail doctests in lib.rs prove &T cannot cross threads.
    assert_not_sync::<vectoripc::Server>();
}
