//! ONVIF device, media and PTZ service calls.

use std::fmt::Write as _;
use std::net::SocketAddr;

use quick_xml::events::Event;

use super::{DEVICE_PATH, MEDIA_PATH, PTZ_PATH, SNAPSHOT_PATH};
use crate::auth::UsernameToken;
use crate::hub::{Formats, VideoFormat};
use crate::server::Context;
use crate::session::STREAM_PATH;

/// The camera's only media profile.
const PROFILE: &str = "main";

const ENVELOPE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:ter="http://www.onvif.org/ver10/error" xmlns:tds="http://www.onvif.org/ver10/device/wsdl" xmlns:trt="http://www.onvif.org/ver10/media/wsdl" xmlns:tptz="http://www.onvif.org/ver20/ptz/wsdl" xmlns:tt="http://www.onvif.org/ver10/schema"><s:Body>"#;
const ENVELOPE_END: &str = "</s:Body></s:Envelope>";

/// One SOAP request.
#[derive(Default)]
pub struct Call {
    /// Local name of the element in the body.
    pub operation: String,
    /// WS-Security login, when one was sent.
    pub token: Option<UsernameToken>,
    profile: Option<String>,
    preset: String,
}

impl Call {
    /// Reads a request; `None` when it is not XML with a SOAP body.
    pub fn parse(xml: &str) -> Option<Self> {
        let mut reader = quick_xml::Reader::from_str(xml);
        let mut depth: usize = 0;
        let mut in_envelope = false;
        let mut body_depth: Option<usize> = None;
        let mut token_depth: Option<usize> = None;
        let mut current = SoapField::None;
        let mut call = Self::default();
        loop {
            let event = reader.read_event().ok()?;
            match &event {
                Event::Start(element) | Event::Empty(element) => {
                    let is_start = matches!(event, Event::Start(_));
                    let name = element.local_name();
                    let local = name.as_ref();
                    if depth == 0 && local == "Envelope" && is_start {
                        in_envelope = true;
                    } else if in_envelope && depth == 1 && local == "Body" && is_start {
                        body_depth = Some(depth);
                    } else if call.operation.is_empty()
                        && body_depth.is_some_and(|d| depth == d + 1)
                    {
                        call.operation = local.to_owned();
                    }
                    if in_envelope && local == "UsernameToken" && token_depth.is_none() {
                        call.token = Some(UsernameToken::default());
                        if is_start {
                            token_depth = Some(depth);
                        }
                    }
                    current = if token_depth.is_some() {
                        match local {
                            "Username" => SoapField::Username,
                            "Password" => SoapField::Password,
                            "Nonce" => SoapField::Nonce,
                            "Created" => SoapField::Created,
                            _ => SoapField::None,
                        }
                    } else if body_depth.is_some() {
                        match local {
                            "ProfileToken" => SoapField::ProfileToken,
                            "PresetToken" => SoapField::PresetToken,
                            _ => SoapField::None,
                        }
                    } else {
                        SoapField::None
                    };
                    if is_start {
                        depth += 1;
                    } else {
                        current = SoapField::None;
                    }
                }
                Event::End(_) => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        in_envelope = false;
                    }
                    if body_depth == Some(depth) {
                        body_depth = None;
                    }
                    if token_depth == Some(depth) {
                        token_depth = None;
                    }
                    current = SoapField::None;
                }
                Event::Text(text) => {
                    call.text(current, text.as_ref());
                }
                // `&amp;` and the like arrive on their own.
                Event::GeneralRef(entity) => {
                    let text = match entity.resolve_char_ref().ok()? {
                        Some(character) => character.to_string(),
                        None => quick_xml::escape::resolve_predefined_entity(entity.as_ref())?
                            .to_string(),
                    };
                    call.text(current, &text);
                }
                Event::Eof => break,
                _ => {}
            }
        }
        (!call.operation.is_empty()).then_some(call)
    }

    fn text(&mut self, field: SoapField, text: &str) {
        match field {
            SoapField::ProfileToken => self.profile.get_or_insert_default().push_str(text),
            SoapField::PresetToken => self.preset.push_str(text),
            SoapField::Username => {
                if let Some(token) = &mut self.token {
                    token.username.push_str(text);
                }
            }
            SoapField::Password => {
                if let Some(token) = &mut self.token {
                    token.digest.push_str(text);
                }
            }
            SoapField::Nonce => {
                if let Some(token) = &mut self.token {
                    token.nonce.push_str(text);
                }
            }
            SoapField::Created => {
                if let Some(token) = &mut self.token {
                    token.created.push_str(text);
                }
            }
            SoapField::None => {}
        }
    }
}

#[derive(Clone, Copy)]
enum SoapField {
    None,
    ProfileToken,
    PresetToken,
    Username,
    Password,
    Nonce,
    Created,
}

/// Answers a call from a client that reached the camera at `local`.
/// Returns whether it succeeded, and the envelope.
pub fn respond(context: &Context, call: &Call, local: SocketAddr) -> (bool, String) {
    let formats = context.hub.formats();
    let device_name = escape(&context.config.name);
    let device_url = format!("http://{local}{DEVICE_PATH}");
    let media_url = format!("http://{local}{MEDIA_PATH}");
    let ptz_url = format!("http://{local}{PTZ_PATH}");
    let has_controls = !context.config.controls.is_empty();
    let wrong_profile = call
        .profile
        .as_deref()
        .is_some_and(|profile| profile.trim() != PROFILE);
    if wrong_profile {
        return fault("Sender", "InvalidArgVal", "NoProfile", "No such profile");
    }

    let (service, body) = match call.operation.as_str() {
        "GetSystemDateAndTime" => ("tds", date_and_time(time::OffsetDateTime::now_utc())),
        "GetDeviceInformation" => {
            let config = &context.config;
            (
                "tds",
                format!(
                    "<tds:Manufacturer>{}</tds:Manufacturer><tds:Model>{}</tds:Model><tds:FirmwareVersion>{}</tds:FirmwareVersion><tds:SerialNumber>{}</tds:SerialNumber><tds:HardwareId>{}</tds:HardwareId>",
                    escape(&config.manufacturer),
                    escape(&config.model),
                    escape(&config.version),
                    config.uuid.simple(),
                    escape(&config.model),
                ),
            )
        }
        "GetCapabilities" => {
            let ptz = if has_controls {
                format!("<tt:PTZ><tt:XAddr>{ptz_url}</tt:XAddr></tt:PTZ>")
            } else {
                String::new()
            };
            (
                "tds",
                format!(
                    "<tds:Capabilities><tt:Device><tt:XAddr>{device_url}</tt:XAddr></tt:Device><tt:Media><tt:XAddr>{media_url}</tt:XAddr><tt:StreamingCapabilities><tt:RTPMulticast>false</tt:RTPMulticast><tt:RTP_TCP>false</tt:RTP_TCP><tt:RTP_RTSP_TCP>true</tt:RTP_RTSP_TCP></tt:StreamingCapabilities></tt:Media>{ptz}</tds:Capabilities>"
                ),
            )
        }
        "GetServices" => {
            let mut services = vec![
                ("http://www.onvif.org/ver10/device/wsdl", &device_url),
                ("http://www.onvif.org/ver10/media/wsdl", &media_url),
            ];
            if has_controls {
                services.push(("http://www.onvif.org/ver20/ptz/wsdl", &ptz_url));
            }
            let mut body = String::new();
            for (namespace, url) in services {
                let _ = write!(
                    body,
                    "<tds:Service><tds:Namespace>{namespace}</tds:Namespace><tds:XAddr>{url}</tds:XAddr><tds:Version><tt:Major>2</tt:Major><tt:Minor>0</tt:Minor></tds:Version></tds:Service>"
                );
            }
            ("tds", body)
        }
        "GetScopes" => {
            let mut body = String::new();
            for scope in super::discovery::scopes(&context.config) {
                let _ = write!(
                    body,
                    "<tds:Scopes><tt:ScopeDef>Fixed</tt:ScopeDef><tt:ScopeItem>{scope}</tt:ScopeItem></tds:Scopes>"
                );
            }
            ("tds", body)
        }
        "GetHostname" => (
            "tds",
            format!(
                "<tds:HostnameInformation><tt:FromDHCP>false</tt:FromDHCP><tt:Name>{device_name}</tt:Name></tds:HostnameInformation>"
            ),
        ),
        "GetProfiles" => ("trt", profile("Profiles", context, &formats)),
        "GetProfile" => ("trt", profile("Profile", context, &formats)),
        "GetVideoSources" => (
            "trt",
            video_format(&formats).map_or_else(String::new, |video| {
                format!(
                    r#"<trt:VideoSources token="video"><tt:Framerate>{}</tt:Framerate>{}</trt:VideoSources>"#,
                    video.fps,
                    resolution(video)
                )
            }),
        ),
        "GetAudioSources" => (
            "trt",
            formats.audio.map_or_else(String::new, |audio| {
                format!(
                    r#"<trt:AudioSources token="microphone"><tt:Channels>{}</tt:Channels></trt:AudioSources>"#,
                    audio.channels
                )
            }),
        ),
        "GetAudioOutputs" => {
            let speaker = r#"<trt:AudioOutputs token="speaker"/>"#;
            let body = if context.config.talkback { speaker } else { "" };
            ("trt", body.to_string())
        }
        "GetStreamUri" => {
            let address = SocketAddr::new(local.ip(), context.rtsp_port);
            ("trt", media_uri(&format!("rtsp://{address}/{STREAM_PATH}")))
        }
        "GetSnapshotUri" => ("trt", media_uri(&format!("http://{local}{SNAPSHOT_PATH}"))),
        operation if has_controls => match ptz(context, operation, call.preset.trim()) {
            Ok(body) => ("tptz", body),
            Err(fault) => return fault,
        },
        _ => return not_supported(),
    };
    let name = &call.operation;
    (
        true,
        format!(
            "{ENVELOPE}<{service}:{name}Response>{body}</{service}:{name}Response>{ENVELOPE_END}"
        ),
    )
}

/// PTZ calls. Nothing moves: the node has no movement spaces, only presets
/// that cannot be changed.
fn ptz(context: &Context, operation: &str, preset: &str) -> Result<String, (bool, String)> {
    let controls = &context.config.controls;
    Ok(match operation {
        "GetNodes" | "GetNode" => format!(
            r#"<tptz:PTZNode token="controls" FixedHomePosition="false"><tt:Name>Controls</tt:Name><tt:SupportedPTZSpaces/><tt:MaximumNumberOfPresets>{}</tt:MaximumNumberOfPresets><tt:HomeSupported>false</tt:HomeSupported></tptz:PTZNode>"#,
            controls.len()
        ),
        "GetConfigurations" | "GetConfiguration" => ptz_configuration("tptz"),
        "GetConfigurationOptions" => "<tptz:PTZConfigurationOptions><tt:Spaces/><tt:PTZTimeout><tt:Min>PT1S</tt:Min><tt:Max>PT1S</tt:Max></tt:PTZTimeout></tptz:PTZConfigurationOptions>".into(),
        "GetPresets" => {
            let mut body = String::new();
            for control in controls {
                let _ = write!(
                    body,
                    r#"<tptz:Preset token="{}"><tt:Name>{}</tt:Name></tptz:Preset>"#,
                    control.token(),
                    control.name()
                );
            }
            body
        }
        "GotoPreset" => {
            let Some(control) = controls.iter().find(|control| control.token() == preset) else {
                return Err(fault("Sender", "InvalidArgVal", "NoToken", "No such preset"));
            };
            if !context.host.control(*control) {
                return Err(fault(
                    "Receiver",
                    "Action",
                    "NotAvailable",
                    &format!("{} is not available with the camera in use", control.name()),
                ));
            }
            String::new()
        }
        "SetPreset" | "RemovePreset" => {
            return Err(fault("Receiver", "Action", "FixedPreset", "The presets are fixed"));
        }
        _ => return Err(not_supported()),
    })
}

fn ptz_configuration(namespace: &str) -> String {
    format!(
        r#"<{namespace}:PTZConfiguration token="controls"><tt:Name>Controls</tt:Name><tt:UseCount>1</tt:UseCount><tt:NodeToken>controls</tt:NodeToken></{namespace}:PTZConfiguration>"#
    )
}

fn not_supported() -> (bool, String) {
    fault(
        "Receiver",
        "ActionNotSupported",
        "NotSupported",
        "This camera does not support the call",
    )
}

fn fault(code: &str, subcode: &str, detail: &str, reason: &str) -> (bool, String) {
    (
        false,
        format!(
            r#"{ENVELOPE}<s:Fault><s:Code><s:Value>s:{code}</s:Value><s:Subcode><s:Value>ter:{subcode}</s:Value><s:Subcode><s:Value>ter:{detail}</s:Value></s:Subcode></s:Subcode></s:Code><s:Reason><s:Text xml:lang="en">{}</s:Text></s:Reason></s:Fault>{ENVELOPE_END}"#,
            escape(reason)
        ),
    )
}

fn video_format(formats: &Formats) -> Option<VideoFormat> {
    formats.video.as_ref().map(|(format, _)| *format)
}

fn resolution(video: VideoFormat) -> String {
    format!(
        "<tt:Resolution><tt:Width>{}</tt:Width><tt:Height>{}</tt:Height></tt:Resolution>",
        video.width, video.height
    )
}

fn media_uri(uri: &str) -> String {
    format!(
        "<trt:MediaUri><tt:Uri>{}</tt:Uri><tt:InvalidAfterConnect>false</tt:InvalidAfterConnect><tt:InvalidAfterReboot>false</tt:InvalidAfterReboot><tt:Timeout>PT0S</tt:Timeout></trt:MediaUri>",
        escape(uri)
    )
}

fn profile(element: &str, context: &Context, formats: &Formats) -> String {
    const MULTICAST: &str = "<tt:Multicast><tt:Address><tt:Type>IPv4</tt:Type><tt:IPv4Address>0.0.0.0</tt:IPv4Address></tt:Address><tt:Port>0</tt:Port><tt:TTL>0</tt:TTL><tt:AutoStart>false</tt:AutoStart></tt:Multicast><tt:SessionTimeout>PT60S</tt:SessionTimeout>";
    let mut xml =
        format!(r#"<trt:{element} token="{PROFILE}" fixed="true"><tt:Name>Main</tt:Name>"#);
    if let Some(video) = video_format(formats) {
        let _ = write!(
            xml,
            r#"<tt:VideoSourceConfiguration token="video"><tt:Name>Camera</tt:Name><tt:UseCount>1</tt:UseCount><tt:SourceToken>video</tt:SourceToken><tt:Bounds x="0" y="0" width="{}" height="{}"/></tt:VideoSourceConfiguration>"#,
            video.width, video.height
        );
    }
    if formats.audio.is_some() {
        xml.push_str(r#"<tt:AudioSourceConfiguration token="microphone"><tt:Name>Microphone</tt:Name><tt:UseCount>1</tt:UseCount><tt:SourceToken>microphone</tt:SourceToken></tt:AudioSourceConfiguration>"#);
    }
    if let Some(video) = video_format(formats) {
        let _ = write!(
            xml,
            r#"<tt:VideoEncoderConfiguration token="h264"><tt:Name>H264</tt:Name><tt:UseCount>1</tt:UseCount><tt:Encoding>H264</tt:Encoding>{}<tt:Quality>5</tt:Quality><tt:RateControl><tt:FrameRateLimit>{fps}</tt:FrameRateLimit><tt:EncodingInterval>1</tt:EncodingInterval><tt:BitrateLimit>{}</tt:BitrateLimit></tt:RateControl><tt:H264><tt:GovLength>{fps}</tt:GovLength><tt:H264Profile>Main</tt:H264Profile></tt:H264>{MULTICAST}</tt:VideoEncoderConfiguration>"#,
            resolution(video),
            video.bitrate / 1000,
            fps = video.fps,
        );
    }
    if let Some(audio) = &formats.audio {
        let _ = write!(
            xml,
            r#"<tt:AudioEncoderConfiguration token="aac"><tt:Name>AAC</tt:Name><tt:UseCount>1</tt:UseCount><tt:Encoding>AAC</tt:Encoding><tt:Bitrate>64</tt:Bitrate><tt:SampleRate>{}</tt:SampleRate>{MULTICAST}</tt:AudioEncoderConfiguration>"#,
            audio.sample_rate_hz / 1000
        );
    }
    if !context.config.controls.is_empty() {
        xml.push_str(&ptz_configuration("tt"));
    }
    if context.config.talkback {
        xml.push_str(r#"<tt:Extension><tt:AudioOutputConfiguration token="speaker"><tt:Name>Speaker</tt:Name><tt:UseCount>1</tt:UseCount><tt:OutputToken>speaker</tt:OutputToken><tt:OutputLevel>100</tt:OutputLevel></tt:AudioOutputConfiguration><tt:AudioDecoderConfiguration token="g711"><tt:Name>G711</tt:Name><tt:UseCount>1</tt:UseCount></tt:AudioDecoderConfiguration></tt:Extension>"#);
    }
    let _ = write!(xml, "</trt:{element}>");
    xml
}

fn date_and_time(now: time::OffsetDateTime) -> String {
    format!(
        "<tds:SystemDateAndTime><tt:DateTimeType>NTP</tt:DateTimeType><tt:DaylightSavings>false</tt:DaylightSavings><tt:TimeZone><tt:TZ>UTC0</tt:TZ></tt:TimeZone><tt:UTCDateTime><tt:Time><tt:Hour>{}</tt:Hour><tt:Minute>{}</tt:Minute><tt:Second>{}</tt:Second></tt:Time><tt:Date><tt:Year>{}</tt:Year><tt:Month>{}</tt:Month><tt:Day>{}</tt:Day></tt:Date></tt:UTCDateTime></tds:SystemDateAndTime>",
        now.hour(),
        now.minute(),
        now.second(),
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}

/// Escapes text for XML, dropping characters XML cannot carry.
pub fn escape(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    quick_xml::escape::escape(&clean).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_operation_login_and_profile() {
        let call = Call::parse(
            r#"<?xml version="1.0"?><e:Envelope xmlns:e="x"><e:Header><w:Security><w:UsernameToken>
            <w:Username>a&amp;b&#99;</w:Username><w:Password Type="d">dig</w:Password>
            <w:Nonce>bm9uY2U=</w:Nonce><u:Created>2026-01-01T00:00:00Z</u:Created>
            </w:UsernameToken></w:Security></e:Header>
            <e:Body><trt:GetStreamUri><trt:ProfileToken>main</trt:ProfileToken></trt:GetStreamUri></e:Body></e:Envelope>"#,
        )
        .unwrap();
        assert_eq!(call.operation, "GetStreamUri");
        assert_eq!(call.profile.as_deref(), Some("main"));
        let token = call.token.unwrap();
        assert_eq!(token.username, "a&bc");
        assert_eq!(token.digest, "dig");
        assert_eq!(token.created, "2026-01-01T00:00:00Z");
    }

    #[test]
    fn rejects_what_is_not_a_soap_call() {
        assert!(Call::parse("hello").is_none());
        assert!(Call::parse("<a><b></a>").is_none());
        assert!(Call::parse("<Envelope><Body/></Envelope>").is_none());
    }

    #[test]
    fn ignores_token_fields_outside_username_token_and_nested_body() {
        let call = Call::parse(
            r#"<e:Envelope><e:Header><w:Security><w:Body><w:FakeOp/></w:Body><w:UsernameToken>
            <w:Username>admin</w:Username><w:Password>dig</w:Password>
            <w:Nonce>bm9uY2U=</w:Nonce><u:Created>2026-01-01T00:00:00Z</u:Created>
            </w:UsernameToken></w:Security></e:Header>
            <e:Body><trt:GetProfiles><Username>evil</Username><Password>bad</Password></trt:GetProfiles></e:Body></e:Envelope>"#,
        )
        .unwrap();
        assert_eq!(call.operation, "GetProfiles");
        let token = call.token.unwrap();
        assert_eq!(token.username, "admin");
        assert_eq!(token.digest, "dig");
    }
}
