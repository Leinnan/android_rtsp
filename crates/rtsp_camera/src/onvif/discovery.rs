//! WS-Discovery: answers the multicast probes ONVIF clients send to find
//! cameras.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use quick_xml::events::Event;
use tokio::net::UdpSocket;

use super::DEVICE_PATH;
use super::soap::escape;
use crate::server::{CameraConfig, Context};

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const PORT: u16 = 3702;
/// How often to join the group again, which covers network changes.
const REJOIN_INTERVAL: Duration = Duration::from_secs(15);

/// Answers probes until the server stops.
pub async fn run(context: Arc<Context>, http_port: u16) {
    let socket = match bind() {
        Ok(socket) => socket,
        Err(error) => {
            tracing::warn!(%error, "ONVIF discovery is off: cannot open its port");
            return;
        }
    };
    let mut rejoin = tokio::time::interval(REJOIN_INTERVAL);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        tokio::select! {
            _ = rejoin.tick() => join_everywhere(&socket),
            received = socket.recv_from(&mut buffer) => {
                let Ok((length, from)) = received else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let Some(message_id) = std::str::from_utf8(&buffer[..length])
                    .ok()
                    .and_then(parse_probe)
                else {
                    continue;
                };
                let Some(ip) = address_towards(from).await else {
                    continue;
                };
                let address = SocketAddr::new(ip, http_port);
                let answer = probe_match(&context.config, &message_id, address);
                let _ = socket.send_to(answer.as_bytes(), from).await;
            }
        }
    }
}

fn bind() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;
    UdpSocket::from_std(socket.into())
}

/// Joins the discovery group on every interface. Interfaces already joined
/// report an error, which is fine.
fn join_everywhere(socket: &UdpSocket) {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    for interface in interfaces {
        if let IpAddr::V4(address) = interface.ip()
            && !address.is_loopback()
        {
            let _ = socket.join_multicast_v4(GROUP, address);
        }
    }
}

/// This device's address on the way to `peer`.
async fn address_towards(peer: SocketAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    socket.connect(peer).await.ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// The message ID of a probe that looks for cameras or for anything.
fn parse_probe(xml: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut current = Vec::new();
    let mut message_id = None;
    let mut is_probe = false;
    let mut types = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(element) | Event::Empty(element) => {
                current = element.local_name().as_ref().to_vec();
                is_probe |= current == b"Probe";
            }
            Event::End(_) => current.clear(),
            Event::Text(text) => {
                let text = text.decode().ok()?;
                match current.as_slice() {
                    b"MessageID" => message_id = Some(text.trim().to_string()),
                    b"Types" => types = text.into_owned(),
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut names = types
        .split_whitespace()
        .map(|name| name.rsplit(':').next().unwrap_or(name))
        .peekable();
    let wanted = names.peek().is_none()
        || names.any(|name| matches!(name, "NetworkVideoTransmitter" | "Device"));
    message_id.filter(|_| is_probe && wanted)
}

/// What the camera says about itself in discovery.
pub fn scopes(config: &CameraConfig) -> Vec<String> {
    let mut scopes = vec![
        "onvif://www.onvif.org/type/video_encoder".to_string(),
        "onvif://www.onvif.org/type/Network_Video_Transmitter".to_string(),
        "onvif://www.onvif.org/Profile/Streaming".to_string(),
    ];
    for (key, value) in [
        ("name", &config.name),
        ("hardware", &config.model),
        ("manufacturer", &config.manufacturer),
    ] {
        if !value.is_empty() {
            scopes.push(format!(
                "onvif://www.onvif.org/{key}/{}",
                percent_encode(value)
            ));
        }
    }
    scopes
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn probe_match(config: &CameraConfig, relates_to: &str, address: SocketAddr) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery" xmlns:dn="http://www.onvif.org/ver10/network/wsdl"><e:Header><w:MessageID>urn:uuid:{}</w:MessageID><w:RelatesTo>{}</w:RelatesTo><w:To>http://schemas.xmlsoap.org/ws/2004/08/addressing/role/anonymous</w:To><w:Action>http://schemas.xmlsoap.org/ws/2005/04/discovery/ProbeMatches</w:Action></e:Header><e:Body><d:ProbeMatches><d:ProbeMatch><w:EndpointReference><w:Address>urn:uuid:{}</w:Address></w:EndpointReference><d:Types>dn:NetworkVideoTransmitter</d:Types><d:Scopes>{}</d:Scopes><d:XAddrs>http://{address}{DEVICE_PATH}</d:XAddrs><d:MetadataVersion>1</d:MetadataVersion></d:ProbeMatch></d:ProbeMatches></e:Body></e:Envelope>"#,
        uuid::Uuid::new_v4(),
        escape(relates_to),
        config.uuid,
        scopes(config).join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(types: &str) -> String {
        format!(
            "<e:Envelope><e:Header><w:MessageID>uuid:1</w:MessageID></e:Header><e:Body><d:Probe>{types}</d:Probe></e:Body></e:Envelope>"
        )
    }

    #[test]
    fn answers_probes_for_cameras_only() {
        let id = Some("uuid:1".to_string());
        assert_eq!(parse_probe(&probe("")), id);
        assert_eq!(parse_probe(&probe("<d:Types/>")), id);
        assert_eq!(
            parse_probe(&probe("<d:Types>dn:NetworkVideoTransmitter</d:Types>")),
            id
        );
        assert_eq!(parse_probe(&probe("<d:Types>x:Printer</d:Types>")), None);
        assert_eq!(
            parse_probe("<e:Envelope><w:MessageID>1</w:MessageID></e:Envelope>"),
            None
        );
        assert_eq!(parse_probe("junk"), None);
    }

    #[test]
    fn scope_values_are_percent_encoded() {
        assert_eq!(percent_encode("Kuchnia ł_1"), "Kuchnia%20%C5%82%5F1");
    }
}
