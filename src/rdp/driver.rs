//! The RDP connection on its own thread (tokio): TCP, TLS, the certificate check, NLA, then the
//! active session. Adapted from `ironrdp-client` 0.1.0 `src/rdp.rs` (Devolutions, MIT/Apache),
//! direct TCP only, with a certificate question before any credentials are sent.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ironrdp_connector::{ConnectorErrorKind, ConnectorResult, Credentials, DesktopSize};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStageBuilder, ActiveStageOutput};
use ironrdp_tokio::{split_tokio_framed, FramedWrite as _};
use ironrdp_core::IntoOwned as _;
use sha2::Digest as _;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// What the driver needs to connect. The password never leaves this struct except to the server.
#[derive(Clone)]
pub struct RdpConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub domain: Option<String>,
    pub password: String,
    pub size: (u16, u16),
    pub scale: u32,
}

impl std::fmt::Debug for RdpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RdpConfig").field("host", &self.host).field("port", &self.port).field("user", &self.user).field("size", &self.size).finish_non_exhaustive()
    }
}

pub enum RdpInput {
    Ops(Vec<ironrdp_input::Operation>),
    Resize { width: u16, height: u16, scale: u32 },
    TrustAnswer(bool),
    ClipboardText(String),
    /// Lets go of every key and button held on the server (the tab lost the keyboard).
    ReleaseAll,
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PointerState {
    Default,
    Hidden,
    Bitmap { rgba: Vec<u8>, width: u16, height: u16, hot_x: u16, hot_y: u16 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum RdpError {
    Unreachable(String),
    WrongLogin,
    NlaRefused,
    /// The certificate differs from the one accepted before (the new fingerprint).
    CertRefused(String),
    Closed(String),
    Other(String),
}

#[derive(Debug)]
pub enum RdpEvent {
    AskCert { fingerprint: String, subject: String },
    Connected { width: u16, height: u16 },
    Pointer(PointerState),
    ClipboardText(String),
    Failed(RdpError),
    Closed,
}

/// A part of the picture, in pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Area {
    /// The server's rectangle (both ends included) cut to a picture of `width` x `height`;
    /// `None` when nothing of it lies inside.
    pub fn of(left: u16, top: u16, right: u16, bottom: u16, width: usize, height: usize) -> Option<Area> {
        let (x, y) = (left as usize, top as usize);
        let (x2, y2) = ((right as usize + 1).min(width), (bottom as usize + 1).min(height));
        (x < x2 && y < y2).then(|| Area { x, y, w: x2 - x, h: y2 - y })
    }

    /// The smallest area that holds both.
    pub fn join(self, o: Area) -> Area {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        let (x2, y2) = ((self.x + self.w).max(o.x + o.w), (self.y + self.h).max(o.y + o.h));
        Area { x, y, w: x2 - x, h: y2 - y }
    }
}

/// What of the picture the tab has not shown yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Dirty {
    #[default]
    Clean,
    Part(Area),
    Whole,
}

impl Dirty {
    pub fn with(self, a: Area) -> Dirty {
        match self {
            Dirty::Clean => Dirty::Part(a),
            Dirty::Part(p) => Dirty::Part(p.join(a)),
            Dirty::Whole => Dirty::Whole,
        }
    }
}

/// Copies `a` of a picture `width` pixels wide from `src` to the same place in `dst`.
pub fn copy_area(dst: &mut [u8], src: &[u8], width: usize, a: Area) {
    for row in a.y..a.y + a.h {
        let from = (row * width + a.x) * 4;
        let to = from + a.w * 4;
        dst[from..to].copy_from_slice(&src[from..to]);
    }
}

/// The pixels of `a` for the texture, every one opaque (see `opaque_pixels`).
pub fn area_pixels(rgba: &[u8], width: usize, a: Area) -> Vec<egui::Color32> {
    let mut out = Vec::with_capacity(a.w * a.h);
    for row in a.y..a.y + a.h {
        let from = (row * width + a.x) * 4;
        out.extend(rgba[from..from + a.w * 4].chunks_exact(4).map(|px| egui::Color32::from_rgb(px[0], px[1], px[2])));
    }
    out
}

/// The server's picture, written by the driver, read by the tab when `dirty` says so. The
/// picture is always whole; `dirty` names the part changed since the tab last looked.
#[derive(Default)]
pub struct Frame {
    pub rgba: Vec<u8>,
    pub width: u16,
    pub height: u16,
    pub dirty: Dirty,
}

pub struct RdpHandle {
    pub input: mpsc::UnboundedSender<RdpInput>,
    pub events: std::sync::mpsc::Receiver<RdpEvent>,
    pub frame: Arc<Mutex<Frame>>,
}

/// Starts the connection on its own thread. `trusted` is the fingerprint accepted before for this
/// host and port; `repaint` is called whenever there is something new for the tab.
pub fn start(cfg: RdpConfig, trusted: Option<String>, repaint: impl Fn() + Send + Sync + 'static) -> RdpHandle {
    let (input, mut input_rx) = mpsc::unbounded_channel();
    let (ev_tx, events) = std::sync::mpsc::channel();
    let frame = Arc::new(Mutex::new(Frame::default()));
    let frame2 = frame.clone();
    let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(repaint);
    std::thread::Builder::new()
        .name("rdp".into())
        .spawn(move || {
            let send = |e: RdpEvent| {
                let _ = ev_tx.send(e);
                repaint();
            };
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => return send(RdpEvent::Failed(RdpError::Other(e.to_string()))),
            };
            let result = rt.block_on(run(cfg, trusted, &mut input_rx, &frame2, &send, &*repaint));
            match result {
                Ok(()) => send(RdpEvent::Closed),
                Err(e) => send(RdpEvent::Failed(e)),
            }
        })
        .expect("spawn the rdp thread");
    RdpHandle { input, events, frame }
}

/// The SHA-256 fingerprint of a certificate (DER), uppercase hex pairs separated by ':'.
pub fn fingerprint(der: &[u8]) -> String {
    sha2::Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// The picture's pixels for the texture, every one opaque (the decoder leaves the alpha
/// undefined). One pass over the picture: no separate alpha pass, no alpha arithmetic.
pub fn opaque_pixels(rgba: &[u8]) -> Vec<egui::Color32> {
    rgba.chunks_exact(4).map(|px| egui::Color32::from_rgb(px[0], px[1], px[2])).collect()
}

/// Sorts a connection error into what the person is told.
pub fn classify(kind: &ConnectorErrorKind, text: &str) -> RdpError {
    match kind {
        ConnectorErrorKind::Credssp(_) | ConnectorErrorKind::AccessDenied => RdpError::WrongLogin,
        ConnectorErrorKind::Negotiation(_) => RdpError::NlaRefused,
        _ if text.contains("TCP connect") => RdpError::Unreachable(text.to_string()),
        _ => RdpError::Other(text.to_string()),
    }
}

trait AsyncReadWrite: AsyncRead + AsyncWrite {}
impl<T> AsyncReadWrite for T where T: AsyncRead + AsyncWrite {}
type Upgraded = ironrdp_tokio::TokioFramed<Box<dyn AsyncReadWrite + Unpin + Send + Sync>>;

/// No Kerberos: NTLM inside CredSSP needs no network requests of its own.
struct NoNetwork;
impl ironrdp_tokio::NetworkClient for NoNetwork {
    async fn send(&mut self, _req: &ironrdp_connector::sspi::generator::NetworkRequest) -> ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::general_err!("Kerberos is not supported"))
    }
}

fn connector_config(cfg: &RdpConfig) -> ironrdp_connector::Config {
    use ironrdp_pdu::gcc::KeyboardType;
    use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
    let platform = if cfg!(windows) {
        MajorPlatformType::WINDOWS
    } else if cfg!(target_os = "macos") {
        MajorPlatformType::MACINTOSH
    } else {
        MajorPlatformType::UNIX
    };
    let codecs = ironrdp_pdu::rdp::capability_sets::client_codecs_capabilities(&[]).unwrap_or_default();
    ironrdp_connector::Config {
        credentials: Credentials::UsernamePassword { username: cfg.user.clone(), password: cfg.password.clone() },
        domain: cfg.domain.clone(),
        enable_tls: false,
        enable_credssp: true,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: 0,
        keyboard_functional_keys_count: 12,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: DesktopSize { width: cfg.size.0, height: cfg.size.1 },
        bitmap: Some(ironrdp_connector::BitmapConfig { color_depth: 32, lossy_compression: true, codecs }),
        client_build: 0,
        client_name: "OSULZER-Connect".to_owned(), // i18n-ok
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(), // i18n-ok
        platform,
        enable_server_pointer: true,
        pointer_software_rendering: false,
        request_data: None,
        autologon: false,
        enable_audio_playback: false,
        compression_type: None,
        multitransport_flags: None,
        performance_flags: Default::default(),
        desktop_scale_factor: cfg.scale,
        hardware_id: None,
        license_cache: None,
        timezone_info: Default::default(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        monitor_layout: None,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_standard_rdp_security: false,
        connection_type: ironrdp_pdu::gcc::ConnectionType::Lan,
        remote_application_mode: false,
        rail_support_level: ironrdp_pdu::rdp::capability_sets::RailSupportLevel::empty(),
        enable_audio_capture: false,
        support_dyn_vc_gfx_protocol: false,
    }
}

/// How long each step of the connection may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Waits until the tab is closed (or dropped).
async fn closed(input: &mut mpsc::UnboundedReceiver<RdpInput>) {
    loop {
        match input.recv().await {
            None | Some(RdpInput::Close) => return,
            _ => {}
        }
    }
}

/// Runs one step of the connection; None when the tab was closed meanwhile, an error after
/// CONNECT_TIMEOUT without an answer.
async fn step<T>(input: &mut mpsc::UnboundedReceiver<RdpInput>, fut: impl core::future::Future<Output = Result<T, RdpError>>) -> Result<Option<T>, RdpError> {
    tokio::select! {
        r = tokio::time::timeout(CONNECT_TIMEOUT, fut) => match r {
            Ok(r) => r.map(Some),
            Err(_) => Err(RdpError::Unreachable(crate::i18n::t("rdp.err.timeout").to_string())),
        },
        _ = closed(input) => Ok(None),
    }
}

async fn run(
    cfg: RdpConfig,
    trusted: Option<String>,
    input: &mut mpsc::UnboundedReceiver<RdpInput>,
    frame: &Arc<Mutex<Frame>>,
    send: &dyn Fn(RdpEvent),
    repaint: &(dyn Fn() + Send + Sync),
) -> Result<(), RdpError> {
    let err = |e: ironrdp_connector::ConnectorError| classify(e.kind(), &e.report().to_string());
    let clip = crate::rdp::clip::Shared::default();
    // TCP, X.224 and TLS: nothing secret goes out yet
    let first = async {
        let stream = TcpStream::connect((cfg.host.as_str(), cfg.port)).await.map_err(|e| RdpError::Unreachable(e.to_string()))?;
        let client_addr = stream.local_addr().map_err(|e| RdpError::Unreachable(e.to_string()))?;
        let mut framed = ironrdp_tokio::TokioFramed::new(stream);
        let drdynvc = ironrdp_dvc::DrdynvcClient::new().with_dynamic_channel(ironrdp_displaycontrol::client::DisplayControlClient::new(|_| Ok(Vec::new())));
        let mut connector = ironrdp_connector::ClientConnector::new(connector_config(&cfg), client_addr)
            .with_static_channel(drdynvc)
            .with_static_channel(ironrdp_cliprdr::CliprdrClient::new(Box::new(crate::rdp::clip::TextClipboard::new(clip.clone()))));
        let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector).await.map_err(err)?;
        let (initial, leftover) = framed.into_inner();
        let (tls, cert) = ironrdp_tls::upgrade(initial, &cfg.host).await.map_err(|e| RdpError::Other(format!("TLS: {e}")))?;
        Ok((connector, should_upgrade, tls, cert, leftover))
    };
    let Some((mut connector, should_upgrade, tls, cert, leftover)) = step(input, first).await? else { return Ok(()) };

    // the certificate: known, new (ask), or changed (refuse) — before any credentials go out
    let der = x509_der(&cert);
    let fp = fingerprint(&der);
    match crate::rdp::map::cert_verdict(trusted.as_deref(), &fp) {
        crate::ftp::remote::HostKeyVerdict::Accept => {}
        crate::ftp::remote::HostKeyVerdict::Refuse => return Err(RdpError::CertRefused(fp)),
        crate::ftp::remote::HostKeyVerdict::Ask => {
            send(RdpEvent::AskCert { fingerprint: fp, subject: cert.tbs_certificate().subject().to_string() });
            loop {
                match input.recv().await {
                    Some(RdpInput::TrustAnswer(true)) => break,
                    Some(RdpInput::TrustAnswer(false)) | Some(RdpInput::Close) | None => return Ok(()),
                    Some(_) => {}
                }
            }
        }
    }

    // NLA (CredSSP) and the rest of the connection
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let erased: Box<dyn AsyncReadWrite + Unpin + Send + Sync> = Box::new(tls);
    let mut framed: Upgraded = ironrdp_tokio::TokioFramed::new_with_leftover(erased, leftover);
    let key = ironrdp_tls::extract_tls_server_public_key(&cert).ok_or_else(|| RdpError::Other("server public key".into()))?.to_owned();
    let host = cfg.host.clone();
    let outcome = {
        let second = async {
            ironrdp_tokio::connect_finalize(upgraded, connector, &mut framed, &mut NoNetwork, ironrdp_connector::ServerName::new(host), key, None)
                .await
                .map_err(err)
        };
        let Some(outcome) = step(input, second).await? else { return Ok(()) };
        outcome
    };
    let result = match outcome {
        ironrdp_connector::ConnectionOutcome::Connected(r) => r,
        ironrdp_connector::ConnectionOutcome::Redirected(_) => return Err(RdpError::Other("server redirection is not supported".into())),
    };
    send(RdpEvent::Connected { width: result.desktop_size.width, height: result.desktop_size.height });
    active(framed, result, input, frame, send, repaint, clip).await
}

fn x509_der(cert: &x509_cert::Certificate) -> Vec<u8> {
    use x509_cert::der::Encode as _;
    cert.to_der().unwrap_or_default()
}

async fn active(
    framed: Upgraded,
    result: ironrdp_connector::ConnectionResult,
    input: &mut mpsc::UnboundedReceiver<RdpInput>,
    frame: &Arc<Mutex<Frame>>,
    send: &dyn Fn(RdpEvent),
    repaint: &(dyn Fn() + Send + Sync),
    clip: crate::rdp::clip::Shared,
) -> Result<(), RdpError> {
    let mut local_text: Option<String> = None;
    let serr = |e: ironrdp_session::SessionError| RdpError::Closed(e.report().to_string());
    let (mut reader, mut writer) = split_tokio_framed(framed);
    let size = result.desktop_size;
    let mut image = DecodedImage::new(PixelFormat::RgbA32, size.width, size.height);
    let mut stage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    let activation_factory = result.activation_factory;
    let mut db = ironrdp_input::Database::new();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    // after Close: one shutdown request, then at most a few seconds for the server's answer
    let mut closing: Option<tokio::time::Instant> = None;
    loop {
        let deadline = closing.unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600));
        let outputs = tokio::select! {
            f = reader.read_pdu() => {
                let (action, payload) = f.map_err(|e| RdpError::Closed(e.to_string()))?;
                stage.process(&mut image, action, &payload, None).map_err(serr)?
            }
            _ = tokio::time::sleep_until(deadline), if closing.is_some() => return Ok(()),
            ev = input.recv(), if closing.is_none() => match ev {
                None | Some(RdpInput::Close) => {
                    closing = Some(tokio::time::Instant::now() + Duration::from_secs(3));
                    stage.graceful_shutdown().map_err(serr)?
                }
                Some(RdpInput::Ops(ops)) => {
                    let events = db.apply(ops);
                    if events.is_empty() { Vec::new() } else { stage.process_fastpath_input(&mut image, &events).map_err(serr)? }
                }
                Some(RdpInput::Resize { width, height, scale }) => {
                    let (w, h) = ironrdp_displaycontrol::pdu::MonitorLayoutEntry::adjust_display_size(u32::from(width), u32::from(height));
                    match stage.encode_resize(w, h, Some(scale), None) {
                        Some(f) => vec![ActiveStageOutput::ResponseFrame(f.map_err(serr)?)],
                        None => Vec::new(),
                    }
                }
                Some(RdpInput::ReleaseAll) => {
                    let events = db.release_all();
                    if events.is_empty() { Vec::new() } else { stage.process_fastpath_input(&mut image, &events).map_err(serr)? }
                }
                Some(RdpInput::ClipboardText(text)) => {
                    // our text is on offer; the server asks for it when someone pastes there
                    local_text = Some(text);
                    match stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>().map(|c| c.initiate_copy(&[crate::rdp::clip::text_format()])) {
                        Some(Ok(m)) => vec![ActiveStageOutput::ResponseFrame(stage.process_svc_processor_messages(m).map_err(serr)?)],
                        _ => Vec::new(),
                    }
                }
                Some(RdpInput::TrustAnswer(_)) => Vec::new(),
            },
            _ = tick.tick() => {
                match stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>().map(|c| c.drive_timeouts()) {
                    Some(Ok(m)) => {
                        let f = stage.process_svc_processor_messages(m).map_err(serr)?;
                        if f.is_empty() { Vec::new() } else { vec![ActiveStageOutput::ResponseFrame(f)] }
                    }
                    _ => Vec::new(),
                }
            }
        };
        // what the clipboard channel noted while the session ran
        let mut outputs = outputs;
        for note in clip.take() {
            use crate::rdp::clip::Note;
            let Some(c) = stage.get_svc_processor_mut::<ironrdp_cliprdr::CliprdrClient>() else { break };
            let msgs = match note {
                Note::Ready => match &local_text {
                    Some(_) => c.initiate_copy(&[crate::rdp::clip::text_format()]).ok(),
                    None => None,
                },
                Note::ServerCopied => c.initiate_paste(ironrdp_cliprdr::pdu::ClipboardFormatId::CF_UNICODETEXT).ok(),
                Note::ServerWantsText => {
                    let text = crate::rdp::clip::to_crlf(local_text.as_deref().unwrap_or(""));
                    c.submit_format_data(ironrdp_cliprdr::pdu::FormatDataResponse::new_unicode_string(&text).into_owned()).ok()
                }
                Note::ServerText(t) => {
                    send(RdpEvent::ClipboardText(t));
                    None
                }
            };
            if let Some(m) = msgs {
                let f = stage.process_svc_processor_messages(m).map_err(serr)?;
                if !f.is_empty() {
                    outputs.push(ActiveStageOutput::ResponseFrame(f));
                }
            }
        }
        let mut updated = false;
        // what this batch changed: the area around all its updates, or everything
        let mut part: Option<Area> = None;
        let mut whole = false;
        for out in outputs {
            match out {
                ActiveStageOutput::ResponseFrame(f) => writer.write_all(&f).await.map_err(|e| RdpError::Closed(e.to_string()))?,
                ActiveStageOutput::GraphicsUpdate(r) => {
                    updated = true;
                    match Area::of(r.left, r.top, r.right, r.bottom, image.width() as usize, image.height() as usize) {
                        Some(a) => part = Some(part.map_or(a, |p| p.join(a))),
                        None => whole = true,
                    }
                }
                ActiveStageOutput::DeactivateAll => {
                    // Deactivation-Reactivation Sequence (after a resize, a reconnect to a session, ...);
                    // adapted from ironrdp-client 0.1.0 rdp.rs
                    let mut seq = activation_factory.create();
                    let mut buf = ironrdp_core::WriteBuf::new();
                    loop {
                        let written = ironrdp_tokio::single_sequence_step_read(&mut reader, &mut seq, &mut buf).await.map_err(|e| RdpError::Closed(e.report().to_string()))?;
                        if written.size().is_some() {
                            writer.write_all(buf.filled()).await.map_err(|e| RdpError::Closed(e.to_string()))?;
                        }
                        if let ironrdp_connector::connection_activation::ConnectionActivationState::Finalized {
                            desktop_size,
                            share_id,
                            static_channel_chunk_size,
                            enable_server_pointer,
                            pointer_software_rendering,
                            ..
                        } = seq.connection_activation_state()
                        {
                            image = DecodedImage::new(PixelFormat::RgbA32, desktop_size.width, desktop_size.height);
                            if !stage.reactivate(seq.io_channel_id(), seq.user_channel_id(), share_id, enable_server_pointer, pointer_software_rendering, static_channel_chunk_size) {
                                return Err(RdpError::Closed("reactivation".into()));
                            }
                            updated = true;
                            whole = true;
                            break;
                        }
                    }
                }
                ActiveStageOutput::PointerDefault => send(RdpEvent::Pointer(PointerState::Default)),
                ActiveStageOutput::PointerHidden => send(RdpEvent::Pointer(PointerState::Hidden)),
                ActiveStageOutput::PointerBitmap(p) => send(RdpEvent::Pointer(PointerState::Bitmap {
                    rgba: p.bitmap_data.clone(),
                    width: p.width,
                    height: p.height,
                    hot_x: p.hotspot_x,
                    hot_y: p.hotspot_y,
                })),
                ActiveStageOutput::Terminate(_) => return Ok(()),
                _ => {}
            }
        }
        // per batch of updates only the changed part of the picture is copied over
        if updated {
            {
                let mut fr = frame.lock().unwrap_or_else(|e| e.into_inner());
                let same_size = fr.width == image.width() && fr.height == image.height() && fr.rgba.len() == image.data().len();
                match part {
                    Some(a) if same_size && !whole => {
                        copy_area(&mut fr.rgba, image.data(), image.width() as usize, a);
                        fr.dirty = fr.dirty.with(a);
                    }
                    _ => {
                        fr.rgba.clear();
                        fr.rgba.extend_from_slice(image.data());
                        fr.width = image.width();
                        fr.height = image.height();
                        fr.dirty = Dirty::Whole;
                    }
                }
            }
            repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_rectangle_becomes_an_area_inside_the_picture() {
        // both ends are included
        assert_eq!(Area::of(10, 20, 19, 29, 100, 100), Some(Area { x: 10, y: 20, w: 10, h: 10 }));
        assert_eq!(Area::of(0, 0, 0, 0, 100, 100), Some(Area { x: 0, y: 0, w: 1, h: 1 }));
        // cut at the picture's edge, nothing when outside or turned around
        assert_eq!(Area::of(90, 95, 200, 200, 100, 100), Some(Area { x: 90, y: 95, w: 10, h: 5 }));
        assert_eq!(Area::of(100, 0, 120, 5, 100, 100), None);
        assert_eq!(Area::of(50, 50, 40, 60, 100, 100), None);
        assert_eq!(Area::of(65535, 65535, 65535, 65535, 100, 100), None);
    }

    #[test]
    fn changed_areas_add_up_to_the_area_around_them() {
        let a = Area { x: 10, y: 10, w: 5, h: 5 };
        let b = Area { x: 40, y: 2, w: 10, h: 4 };
        assert_eq!(a.join(b), Area { x: 10, y: 2, w: 40, h: 13 });
        assert_eq!(Dirty::Clean.with(a), Dirty::Part(a));
        assert_eq!(Dirty::Part(a).with(b), Dirty::Part(a.join(b)));
        assert_eq!(Dirty::Whole.with(a), Dirty::Whole);
    }

    #[test]
    fn only_the_area_is_copied_and_converted() {
        // a picture of 4 x 3: every pixel's red is its number
        let src: Vec<u8> = (0..12u8).flat_map(|i| [i, 100, 200, 0]).collect();
        let mut dst = vec![0u8; src.len()];
        let a = Area { x: 1, y: 1, w: 2, h: 2 };
        copy_area(&mut dst, &src, 4, a);
        let reds: Vec<u8> = dst.chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!(reds, [0, 0, 0, 0, 0, 5, 6, 0, 0, 9, 10, 0]);
        let px = area_pixels(&src, 4, a);
        assert_eq!(px, [5u8, 6, 9, 10].map(|r| egui::Color32::from_rgb(r, 100, 200)));
        // the whole picture as an area gives what the whole-picture conversion gives
        assert_eq!(area_pixels(&src, 4, Area { x: 0, y: 0, w: 4, h: 3 }), opaque_pixels(&src));
    }

    #[test]
    fn the_server_draws_no_pointer_into_the_picture() {
        // the tab draws the pointer; a pointer in the picture would re-send the screen on every move
        let c = RdpConfig { host: "h".into(), port: 3389, user: "u".into(), domain: None, password: "p".into(), size: (800, 600), scale: 100 };
        assert!(!connector_config(&c).pointer_software_rendering);
    }

    #[test]
    fn the_frame_is_made_opaque() {
        let px = opaque_pixels(&[1, 2, 3, 0, 4, 5, 6, 7]);
        assert_eq!(px, vec![egui::Color32::from_rgba_unmultiplied(1, 2, 3, 255), egui::Color32::from_rgba_unmultiplied(4, 5, 6, 255)]);
    }

    #[test]
    fn a_fingerprint_is_sha256_in_hex_pairs() {
        let f = fingerprint(b"abc");
        assert!(f.starts_with("BA:78:16:BF:"), "{f}");
        assert_eq!(f.split(':').count(), 32);
    }

    #[test]
    fn the_password_is_not_in_the_debug_text() {
        let c = RdpConfig { host: "h".into(), port: 3389, user: "u".into(), domain: None, password: "geheim123".into(), size: (800, 600), scale: 100 };
        assert!(!format!("{c:?}").contains("geheim123"));
    }
}
