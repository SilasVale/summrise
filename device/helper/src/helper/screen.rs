//! The screen capture behind `POST /capture`, and its PNG encoding.
//!
//! The desktop is captured through `summrise_winsys` on Windows and refused
//! with a sentence everywhere else; a locked or disconnected session is a
//! refusal too, because a black frame is not a picture of anything. The parent
//! module owns the server that calls this.

/// One picture of the session this helper runs in.
pub(super) struct Picture {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) png: String,
}

/// Capture the desktop, or say why it cannot be captured.
///
/// A locked session answers `Winlogon` when asked for its input desktop, and a disconnected one
/// renders nothing; both are refusals with a sentence, because a black frame is not a picture of
/// anything and would be read as "the screen is black".
pub(super) fn capture() -> Result<Picture, String> {
    #[cfg(windows)]
    {
        // The HTTP handler runs on a thread that may not be on the input desktop even when the
        // process is: attach before GDI, or GetDC answers ERROR_INVALID_HANDLE while the user is
        // looking at a perfectly good screen.
        let _input = summrise_winsys::attach_input_desktop().map_err(|error| {
            format!("the capture thread could not attach to the input desktop: {error}")
        })?;
        let desktop = summrise_winsys::input_desktop_name()
            .map_err(|error| format!("the input desktop could not be read: {error}"))?;
        if desktop != "Default" {
            return Err(format!("the session is locked ({desktop})"));
        }
        let station = summrise_winsys::process_window_station_name().unwrap_or_else(|_| "?".into());
        let thread_desktop =
            summrise_winsys::current_thread_desktop_name().unwrap_or_else(|_| "?".into());
        let screen = summrise_winsys::capture_primary_screen()
            .map_err(|error| capture_refusal(&error, &station, &thread_desktop))?;
        if is_uniform(&screen.rgba) {
            return Err("the session is not being displayed: every pixel is the same".to_owned());
        }
        let png = encode_png(screen.width, screen.height, &screen.rgba)?;
        use base64::Engine;
        Ok(Picture {
            width: screen.width,
            height: screen.height,
            png: base64::engine::general_purpose::STANDARD.encode(png),
        })
    }
    #[cfg(not(windows))]
    {
        Err("screen capture is Windows-only".to_owned())
    }
}

/// The sentence a capture refusal gets. A displayed desktop never reaches this; a session with no
/// surface fails inside GDI, and the operator needs to know that the session is the problem, not the
/// command. The raw stage stays available only when it is not a surface failure.
pub(super) fn capture_refusal(error: &std::io::Error, station: &str, desktop: &str) -> String {
    let detail = error.to_string();
    let surface = error.raw_os_error() == Some(6)
        || detail.contains("BitBlt")
        || detail.contains("GetDC")
        || detail.contains("CreateDIBSection")
        || detail.contains("SelectObject");
    if surface {
        "the session is not being displayed: the desktop has no surface to capture".to_owned()
    } else {
        format!("the screen could not be captured: {error} (winsta={station}, desktop={desktop})")
    }
}

/// Whether every pixel is identical: the signature of a desktop nobody is looking at.
pub(super) fn is_uniform(rgba: &[u8]) -> bool {
    let pixels = rgba.as_chunks::<4>().0;
    let Some(first) = pixels.first() else {
        return true;
    };
    pixels.iter().all(|pixel| pixel == first)
}

pub(super) fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| format!("the PNG header could not be written: {error}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|error| format!("the PNG data could not be written: {error}"))?;
    }
    Ok(out)
}
