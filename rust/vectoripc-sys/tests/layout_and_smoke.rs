//! Layout locks and end-to-end smoke coverage for the FFI surface.
//!
//! The live ping at the end is a *synthetic* VectorIPC exchange inside
//! this test process. It is not, and must not be presented as, the
//! Task agent pipe (a separate `\\.\pipe\task-agent-...` JSON protocol).

use std::ffi::{CStr, CString};
use std::sync::mpsc;
use std::thread;

use vectoripc_sys::*;

fn cstr(ptr: *const std::os::raw::c_char) -> String {
    assert!(!ptr.is_null(), "name pointer must never be null");
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

#[test]
fn abi_layout_is_locked() {
    assert_eq!(core::mem::size_of::<vipc_error>(), 12);
    assert_eq!(core::mem::offset_of!(vipc_error, platform_code), 8);
    assert_eq!(core::mem::size_of::<vipc_message>(), 24);
    assert_eq!(core::mem::offset_of!(vipc_message, correlation_id), 16);
    assert_eq!(VIPC_ABI_VERSION, 1);
    assert_eq!(VIPC_WIRE_HEADER_SIZE, 32);
    assert_eq!(VIPC_APP_OPERATION_MIN, 0x100);
    assert_eq!(VIPC_MAX_PAYLOAD_BYTES, 16 * 1024 * 1024);
    assert_eq!(VIPC_FLAG_KNOWN_MASK, VIPC_FLAG_ERROR);
}

#[test]
fn names_and_version() {
    unsafe {
        assert_eq!(vipc_abi_version(), 1);
        assert_eq!(cstr(vipc_status_name(VIPC_OK)), "ok");
        assert_eq!(
            cstr(vipc_status_name(VIPC_ERR_PAYLOAD_TOO_LARGE)),
            "payload-too-large"
        );
        assert_eq!(cstr(vipc_status_name(999)), "unknown");
        assert_eq!(
            cstr(vipc_phase_name(VIPC_PHASE_WAIT_READABLE)),
            "wait-readable"
        );
        assert_eq!(cstr(vipc_phase_name(999)), "unknown");
        assert_eq!(
            cstr(vipc_protocol_status_name(VIPC_PROTOCOL_BAD_MAGIC)),
            "bad-magic"
        );
        assert_eq!(cstr(vipc_protocol_status_name(999)), "unknown");
    }
}

#[test]
fn endpoint_validation_matches_c_grammar() {
    unsafe {
        let valid = CString::new("my-helper_1.2").unwrap();
        assert_eq!(vipc_endpoint_is_valid(valid.as_ptr()), 1);
        let empty = CString::new("").unwrap();
        assert_eq!(vipc_endpoint_is_valid(empty.as_ptr()), 0);
        let bad_char = CString::new("bad/name").unwrap();
        assert_eq!(vipc_endpoint_is_valid(bad_char.as_ptr()), 0);
        let too_long = CString::new("a".repeat(81)).unwrap();
        assert_eq!(vipc_endpoint_is_valid(too_long.as_ptr()), 0);
        let at_max = CString::new("a".repeat(80)).unwrap();
        assert_eq!(vipc_endpoint_is_valid(at_max.as_ptr()), 1);
        assert_eq!(vipc_endpoint_is_valid(std::ptr::null()), 0);
    }
}

#[test]
fn error_clear_is_null_safe_and_zeroes() {
    unsafe {
        vipc_error_clear(std::ptr::null_mut());
        let mut error = vipc_error {
            status: 20,
            phase: 11,
            platform_code: 5,
        };
        vipc_error_clear(&mut error);
        assert_eq!(error, vipc_error::default());
    }
}

#[test]
fn protocol_encode_decode_round_trip_and_fail_closed() {
    unsafe {
        let message = vipc_message {
            kind: VIPC_KIND_REQUEST,
            flags: VIPC_FLAG_NONE,
            operation: VIPC_APP_OPERATION_MIN, // synthetic ping op
            payload_size: 4,
            correlation_id: 42,
        };
        assert_eq!(vipc_protocol_validate(&message), VIPC_PROTOCOL_OK);

        let mut header = [0u8; VIPC_WIRE_HEADER_SIZE as usize];
        assert_eq!(
            vipc_protocol_encode(&message, header.as_mut_ptr()),
            VIPC_PROTOCOL_OK
        );
        assert_eq!(&header[0..4], b"VIPC");

        let sentinel = vipc_message {
            kind: 99,
            ..Default::default()
        };
        let mut decoded = sentinel;
        assert_eq!(
            vipc_protocol_decode(header.as_ptr(), &mut decoded),
            VIPC_PROTOCOL_OK
        );
        assert_eq!(decoded, message);

        // Transactional decode: bad magic leaves the output untouched.
        let mut bad = header;
        bad[0] = b'X';
        let mut out = sentinel;
        assert_eq!(
            vipc_protocol_decode(bad.as_ptr(), &mut out),
            VIPC_PROTOCOL_BAD_MAGIC
        );
        assert_eq!(out, sentinel);

        // Validation domains stay separate and fail closed.
        let bad_kind = vipc_message { kind: 0, ..message };
        assert_eq!(vipc_protocol_validate(&bad_kind), VIPC_PROTOCOL_BAD_KIND);
        let bad_flags = vipc_message {
            flags: 0x8000_0000,
            ..message
        };
        assert_eq!(vipc_protocol_validate(&bad_flags), VIPC_PROTOCOL_BAD_FLAGS);
        let oversized = vipc_message {
            payload_size: VIPC_MAX_PAYLOAD_BYTES + 1,
            ..message
        };
        assert_eq!(
            vipc_protocol_validate(&oversized),
            VIPC_PROTOCOL_PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            vipc_protocol_validate(std::ptr::null()),
            VIPC_PROTOCOL_BAD_ARGUMENT
        );
    }
}

fn endpoint_cstring() -> CString {
    // Endpoint grammar is [A-Za-z0-9._-]; pid keeps it unique per test run.
    CString::new(format!("vectoripc-sys-smoke-{}", std::process::id())).unwrap()
}

#[test]
fn synthetic_ping_echo_and_readiness() {
    if std::env::consts::OS != "windows" {
        // POSIX transport is the explicit UNSUPPORTED stub; the native
        // suite owns platform coverage. Still assert the stub contract.
        unsafe {
            let endpoint = endpoint_cstring();
            let mut server: *mut vipc_server = std::ptr::null_mut();
            let mut error = vipc_error::default();
            let status = vipc_server_create(endpoint.as_ptr(), &mut server, &mut error);
            assert_eq!(status, VIPC_ERR_UNSUPPORTED);
            assert!(server.is_null());
        }
        return;
    }

    let endpoint = endpoint_cstring();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let server_endpoint = endpoint.clone();
    let server_thread = thread::spawn(move || unsafe {
        let mut server: *mut vipc_server = std::ptr::null_mut();
        let mut error = vipc_error::default();
        let status = vipc_server_create(server_endpoint.as_ptr(), &mut server, &mut error);
        if status != VIPC_OK || server.is_null() {
            let _ = ready_tx.send(Err(format!(
                "server_create status={} ({}) phase={}",
                status,
                cstr(vipc_status_name(status)),
                error.phase
            )));
            return;
        }
        let _ = ready_tx.send(Ok(()));

        let mut channel: *mut vipc_channel = std::ptr::null_mut();
        let status = vipc_server_accept(server, 5000, &mut channel, &mut error);
        assert_eq!(
            status,
            VIPC_OK,
            "accept failed: {}",
            cstr(vipc_status_name(status))
        );
        assert_ne!(vipc_channel_peer_pid(channel), 0);

        let mut request = vipc_message::default();
        let mut payload = [0u8; 64];
        let mut payload_size: u32 = 0;
        let status = vipc_channel_receive(
            channel,
            &mut request,
            payload.as_mut_ptr() as *mut _,
            payload.len() as u32,
            &mut payload_size,
            5000,
            &mut error,
        );
        assert_eq!(
            status,
            VIPC_OK,
            "receive failed: {}",
            cstr(vipc_status_name(status))
        );
        assert_eq!(request.operation, VIPC_APP_OPERATION_MIN);
        assert_eq!(&payload[..payload_size as usize], b"ping");

        let response = vipc_message {
            kind: VIPC_KIND_RESPONSE,
            payload_size,
            correlation_id: request.correlation_id,
            ..request
        };
        let status = vipc_channel_send(
            channel,
            &response,
            payload.as_ptr() as *const _,
            5000,
            &mut error,
        );
        assert_eq!(
            status,
            VIPC_OK,
            "send failed: {}",
            cstr(vipc_status_name(status))
        );

        vipc_channel_destroy(channel);
        vipc_server_destroy(server);
    });

    ready_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("server thread did not signal readiness")
        .expect("server_create failed");

    unsafe {
        let mut error = vipc_error::default();
        let mut channel: *mut vipc_channel = std::ptr::null_mut();
        let status = vipc_client_connect(endpoint.as_ptr(), 5000, &mut channel, &mut error);
        assert_eq!(
            status,
            VIPC_OK,
            "connect failed: {} phase={} platform={}",
            cstr(vipc_status_name(status)),
            error.phase,
            error.platform_code
        );
        assert_eq!(vipc_channel_is_open(channel), 1);

        // Readiness timeout is non-destructive: nothing sent yet.
        assert_eq!(
            vipc_channel_wait_readable(channel, 50, &mut error),
            VIPC_ERR_TIMEOUT
        );
        assert_eq!(vipc_channel_is_open(channel), 1);

        let request = vipc_message {
            kind: VIPC_KIND_REQUEST,
            operation: VIPC_APP_OPERATION_MIN,
            payload_size: 4,
            correlation_id: 7,
            ..Default::default()
        };
        let status = vipc_channel_send(
            channel,
            &request,
            b"ping".as_ptr() as *const _,
            5000,
            &mut error,
        );
        assert_eq!(status, VIPC_OK);

        let mut response = vipc_message::default();
        let mut payload = [0u8; 64];
        let mut payload_size: u32 = 0;
        let status = vipc_channel_receive(
            channel,
            &mut response,
            payload.as_mut_ptr() as *mut _,
            payload.len() as u32,
            &mut payload_size,
            5000,
            &mut error,
        );
        assert_eq!(status, VIPC_OK);
        assert_eq!(response.kind, VIPC_KIND_RESPONSE);
        assert_eq!(response.correlation_id, 7);
        assert_eq!(&payload[..payload_size as usize], b"ping");

        vipc_channel_destroy(channel);
    }

    server_thread.join().expect("server thread panicked");
}
