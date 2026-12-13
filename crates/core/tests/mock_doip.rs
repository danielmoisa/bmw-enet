//! End-to-end tests against an in-process mock DoIP entity.
//!
//! These exercise the real TCP path, framing, routing activation and the
//! diagnostic request/response loop without needing a car or adapter.

use bmw_enet_core::doip::{
    AliveCheckRequest, DiagnosticMessage, RoutingActivationResponse, payload_type,
};
use bmw_enet_core::transport::TcpTransport;
use bmw_enet_core::{Session, uds};
use tokio::net::TcpListener;

const TESTER: u16 = 0x0E00;
const ENTITY: u16 = 0x0001;

/// Bind an ephemeral port and return (listener, "host:port").
async fn bind() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    (listener, addr)
}

#[tokio::test]
async fn routing_activation_then_read_rpm() {
    let (listener, addr) = bind().await;

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut t = TcpTransport::from_stream(stream);

        // 1. Expect a routing activation request from the tester.
        let frame = t.recv_frame().await.unwrap();
        assert_eq!(
            frame.header.payload_type,
            payload_type::ROUTING_ACTIVATION_REQUEST
        );
        assert_eq!(&frame.payload[..2], &[0x0E, 0x00]); // source address

        // 2. Accept it.
        let resp = RoutingActivationResponse {
            tester_address: TESTER,
            entity_address: ENTITY,
            response_code: 0x10, // success
            oem: None,
        };
        t.send_frame(&resp.frame(0x02)).await.unwrap();

        // 3. Expect a diagnostic request for PID 0x0C.
        let frame = t.recv_frame().await.unwrap();
        assert_eq!(frame.header.payload_type, payload_type::DIAGNOSTIC_MESSAGE);
        let msg = DiagnosticMessage::decode(&frame.payload).unwrap();
        assert_eq!(msg.source_address, TESTER);
        assert_eq!(msg.target_address, ENTITY);
        assert_eq!(&msg.data[..], &[0x01, 0x0C]);

        // 4. Answer with RPM = 1726.
        let reply = DiagnosticMessage::new(ENTITY, TESTER, vec![0x41, 0x0C, 0x1A, 0xF8]);
        t.send_frame(&reply.frame(0x02)).await.unwrap();
    });

    let mut session = Session::connect(&addr, TESTER, ENTITY).await.unwrap();
    let response = session.request(&uds::obd_read_pid(0x0C)).await.unwrap();

    assert_eq!(&response.data[..], &[0x41, 0x0C, 0x1A, 0xF8]);
    assert_eq!(uds::parse_rpm(&response.data), Some(1726.0));

    server.await.unwrap();
}

#[tokio::test]
async fn answers_alive_check_before_diagnostic_reply() {
    let (listener, addr) = bind().await;

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut t = TcpTransport::from_stream(stream);

        let _ = t.recv_frame().await.unwrap(); // routing activation request
        let resp = RoutingActivationResponse {
            tester_address: TESTER,
            entity_address: ENTITY,
            response_code: 0x10,
            oem: None,
        };
        t.send_frame(&resp.frame(0x02)).await.unwrap();

        let _ = t.recv_frame().await.unwrap(); // diagnostic request

        // Interleave an alive-check request; the session must answer it.
        let alive = AliveCheckRequest {
            source_address: ENTITY,
        };
        t.send_frame(&alive.frame(0x02)).await.unwrap();

        let frame = t.recv_frame().await.unwrap();
        assert_eq!(
            frame.header.payload_type,
            payload_type::ALIVE_CHECK_RESPONSE
        );
        assert_eq!(&frame.payload[..], &[0x00, 0x01]);

        let reply = DiagnosticMessage::new(ENTITY, TESTER, vec![0x41, 0x0C, 0x1A, 0xF8]);
        t.send_frame(&reply.frame(0x02)).await.unwrap();
    });

    let mut session = Session::connect(&addr, TESTER, ENTITY).await.unwrap();
    let response = session.request(&uds::obd_read_pid(0x0C)).await.unwrap();
    assert_eq!(uds::parse_rpm(&response.data), Some(1726.0));

    server.await.unwrap();
}
