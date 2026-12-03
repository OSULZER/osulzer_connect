//! Text clipboard with the server (CLIPRDR, CF_UNICODETEXT only). The backend's callbacks run on
//! the driver thread inside the session; they only note what happened, the driver answers.

use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest, FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};
use std::sync::{Arc, Mutex};

/// Windows wants CRLF line ends in clipboard text.
pub fn to_crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Clipboard text from the server with the line ends the app uses.
pub fn from_crlf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// What the backend saw, for the driver to act on.
#[derive(Debug, PartialEq)]
pub enum Note {
    /// The channel is up (send our text, if any).
    Ready,
    /// Something with text was copied on the server: ask for it.
    ServerCopied,
    /// The text the server sent.
    ServerText(String),
    /// The server pastes: it wants our text.
    ServerWantsText,
}

#[derive(Clone, Default, Debug)]
pub struct Shared(Arc<Mutex<Vec<Note>>>);

impl Shared {
    fn push(&self, n: Note) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(n);
    }
    pub fn take(&self) -> Vec<Note> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[derive(Debug)]
pub struct TextClipboard {
    shared: Shared,
}

impl TextClipboard {
    pub fn new(shared: Shared) -> Self {
        Self { shared }
    }
}

impl ironrdp_core::AsAny for TextClipboard {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }
}

impl CliprdrBackend for TextClipboard {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }
    fn on_ready(&mut self) {
        self.shared.push(Note::Ready);
    }
    fn on_request_format_list(&mut self) {
        self.shared.push(Note::Ready);
    }
    fn on_process_negotiated_capabilities(&mut self, _capabilities: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        if available_formats.iter().any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT) {
            self.shared.push(Note::ServerCopied);
        }
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        if request.format == ClipboardFormatId::CF_UNICODETEXT {
            self.shared.push(Note::ServerWantsText);
        }
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if !response.is_error() {
            if let Ok(s) = response.to_unicode_string() {
                self.shared.push(Note::ServerText(from_crlf(&s)));
            }
        }
    }
    fn on_file_contents_request(&mut self, _request: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _response: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _data_id: LockDataId) {}
    fn on_unlock(&mut self, _data_id: LockDataId) {}
}

/// The text format we offer.
pub fn text_format() -> ClipboardFormat {
    ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_goes_to_the_server_with_crlf() {
        assert_eq!(to_crlf("a\nb\r\nc"), "a\r\nb\r\nc");
    }

    #[test]
    fn text_from_the_server_has_plain_line_ends() {
        assert_eq!(from_crlf("a\r\nb\r\n"), "a\nb\n");
    }

    #[test]
    fn the_backend_notes_a_copy_on_the_server_only_with_text() {
        use ironrdp_cliprdr::backend::CliprdrBackend as _;
        use ironrdp_cliprdr::pdu::{ClipboardFormat, ClipboardFormatId};
        let shared = Shared::default();
        let mut b = TextClipboard::new(shared.clone());
        b.on_remote_copy(&[ClipboardFormat::new(ClipboardFormatId::new(49999))]);
        assert!(shared.take().is_empty());
        b.on_remote_copy(&[ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]);
        assert!(matches!(shared.take().as_slice(), [Note::ServerCopied]));
    }
}
