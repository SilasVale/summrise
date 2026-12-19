//! Media content blocks and output caps at the MCP result boundary.
//!
//! `browser.screenshot` and `screen.capture` answer with an MCP **image content block** (base64
//! inside the protocol) plus a small JSON metadata block; `format: "json"` keeps the single JSON
//! text block for non-vision clients. The default AI-facing image is capped at
//! [`IMAGE_CAP_BYTES`] of PNG and [`IMAGE_CAP_SIDE`] pixels on its longest side; `full: true` opts
//! into [`IMAGE_FULL_BYTES`] / [`IMAGE_FULL_SIDE`]. The default byte cap is deliberately 512 KiB
//! (inside the contract's ≤1 MiB ceiling): base64 expands it to ~683 KiB, so the JSON-RPC answer
//! still fits the 1 MiB group MCP frame. A larger capture is only a local-call option; over
//! `/mcp/all` the existing 1 MiB mesh frame limit applies to any answer.
//!
//! `files.read`, `runs.exec`, `terminal.read` and `browser.eval` carry one page of at most
//! [`OUTPUT_CAP_BYTES`] of output by default, marked `truncated` with cursor / `next` hints;
//! an explicit argument (`max_bytes`, `max_output_bytes`, or the existing `limit`/`cursor`) can
//! retrieve up to [`OUTPUT_MAX_BYTES`] per call. Only output payloads are cut: ids, exit codes,
//! session facts, flags and every other non-output field are untouched, and errors (including
//! `runs.exec`'s executed-failure `structuredContent`) keep their shape while their output fields
//! are capped the same way.
//!
//! Shaping runs after the capability returned and before the answer is assembled: capabilities,
//! audit rows and action cards see the same arguments and facts as before.

use std::io::Cursor;

use base64::Engine as _;
use rmcp::model::ContentBlock;
use serde_json::{json, Map, Value};
use summrise_core::capabilities::{
    IMAGE_CAP_BYTES, IMAGE_CAP_SIDE, IMAGE_FULL_BYTES, IMAGE_FULL_SIDE, OUTPUT_CAP_BYTES,
    OUTPUT_MAX_BYTES,
};

use super::{ToolError, BASE64};

/// The shaped answer a capability call hands to the finish path.
pub(crate) struct CapabilityAnswer {
    /// The answer text: the plain text/JSON answer, or for an image the small metadata JSON (the
    /// audit/cards/events read only closed facts from here, never the image bytes).
    pub(crate) text: String,
    /// Protocol content blocks when the answer is not a single text block (image answers).
    pub(crate) content: Option<Vec<ContentBlock>>,
}

impl CapabilityAnswer {
    pub(crate) fn plain(text: String) -> Self {
        CapabilityAnswer {
            text,
            content: None,
        }
    }
}

/// What argument shaping applies to one tool call; carried from argument stripping to result
/// shaping.
pub(crate) enum Shaping {
    None,
    Image {
        full: bool,
        format: ImageFormat,
        /// The caller's arguments before `full`/`format` were removed, for the `next` hint.
        base: Map<String, Value>,
    },
    FilesRead {
        cursor: u64,
        max_bytes: Option<u64>,
        encoding_base64: bool,
        base: Map<String, Value>,
    },
    RunsExec {
        max_output_bytes: Option<u64>,
        base: Map<String, Value>,
    },
    TerminalRead {
        requested_cursor: u64,
        explicit_limit: Option<u64>,
        base: Map<String, Value>,
    },
    BrowserEval {
        max_bytes: Option<u64>,
        base: Map<String, Value>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageFormat {
    Image,
    Json,
}

/// Take the shaping-only arguments out of the map the capability sees, and validate them.
///
/// The new arguments (`full`, `format`, `cursor`, `max_bytes`, `max_output_bytes`) are declared by
/// the tool schemas and validated there for ordinary calls; this function is the second, closed
/// gate for calls that reach a capability without schema preflight, and it removes them so the
/// capability parsers keep their exact existing shapes. `terminal.read`'s `cursor`/`limit` are
/// real capability arguments and are left in place.
pub(crate) fn take_shaping(
    name: &str,
    arguments: &mut Map<String, Value>,
) -> Result<Shaping, ToolError> {
    match name {
        "browser.screenshot" | "screen.capture" => {
            let base = arguments.clone();
            let full = take_bool(arguments, "full", name)?.unwrap_or(false);
            let format = take_format(arguments, "format", name)?.unwrap_or(ImageFormat::Image);
            Ok(Shaping::Image { full, format, base })
        }
        "files.read" => {
            let base = arguments.clone();
            let cursor = take_u64(arguments, "cursor", name)?.unwrap_or(0);
            let max_bytes = take_u64(arguments, "max_bytes", name)?;
            validate_max(name, "max_bytes", max_bytes)?;
            let encoding_base64 =
                arguments.get("encoding").and_then(Value::as_str) == Some("base64");
            Ok(Shaping::FilesRead {
                cursor,
                max_bytes,
                encoding_base64,
                base,
            })
        }
        "runs.exec" => {
            let base = arguments.clone();
            let max_output_bytes = take_u64(arguments, "max_output_bytes", name)?;
            validate_max(name, "max_output_bytes", max_output_bytes)?;
            Ok(Shaping::RunsExec {
                max_output_bytes,
                base,
            })
        }
        "terminal.read" => {
            let base = arguments.clone();
            let requested_cursor = arguments.get("cursor").and_then(Value::as_u64).unwrap_or(0);
            let explicit_limit = arguments.get("limit").and_then(Value::as_u64);
            Ok(Shaping::TerminalRead {
                requested_cursor,
                explicit_limit,
                base,
            })
        }
        "browser.eval" => {
            let base = arguments.clone();
            let max_bytes = take_u64(arguments, "max_bytes", name)?;
            validate_max(name, "max_bytes", max_bytes)?;
            Ok(Shaping::BrowserEval { max_bytes, base })
        }
        _ => Ok(Shaping::None),
    }
}

/// Shape one capability result: wrap plain text, cap output, or assemble image content blocks.
pub(crate) fn shape(
    name: &str,
    shaping: Shaping,
    result: Result<String, ToolError>,
) -> Result<CapabilityAnswer, ToolError> {
    match result {
        Err(error) => Err(shape_error(name, shaping, error)),
        Ok(text) => match shaping {
            Shaping::None => Ok(CapabilityAnswer::plain(text)),
            Shaping::Image { full, format, base } => shape_image(name, full, format, &base, &text),
            Shaping::FilesRead {
                cursor,
                max_bytes,
                encoding_base64,
                base,
            } => Ok(shape_files_read(
                name,
                cursor,
                max_bytes,
                encoding_base64,
                &base,
                text,
            )),
            Shaping::RunsExec {
                max_output_bytes,
                base,
            } => Ok(shape_runs_exec(name, max_output_bytes, &base, text)),
            Shaping::TerminalRead {
                requested_cursor,
                explicit_limit,
                base,
            } => Ok(shape_terminal_read(
                name,
                requested_cursor,
                explicit_limit,
                &base,
                text,
            )),
            Shaping::BrowserEval { max_bytes, base } => {
                Ok(shape_browser_eval(name, max_bytes, &base, text))
            }
        },
    }
}

// ── Argument helpers ────────────────────────────────────────────────────────────────────────────

fn take_u64(
    arguments: &mut Map<String, Value>,
    key: &str,
    tool: &str,
) -> Result<Option<u64>, ToolError> {
    match arguments.remove(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number.as_u64().map(Some).ok_or_else(|| {
            ToolError::Arguments(format!(
                "{tool}: the argument `{key}` must be a non-negative integer"
            ))
        }),
        Some(_) => Err(ToolError::Arguments(format!(
            "{tool}: the argument `{key}` must be a non-negative integer"
        ))),
    }
}

fn take_bool(
    arguments: &mut Map<String, Value>,
    key: &str,
    tool: &str,
) -> Result<Option<bool>, ToolError> {
    match arguments.remove(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(value)),
        Some(_) => Err(ToolError::Arguments(format!(
            "{tool}: the argument `{key}` must be true or false"
        ))),
    }
}

fn take_format(
    arguments: &mut Map<String, Value>,
    key: &str,
    tool: &str,
) -> Result<Option<ImageFormat>, ToolError> {
    match arguments.remove(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text == "image" => Ok(Some(ImageFormat::Image)),
        Some(Value::String(text)) if text == "json" => Ok(Some(ImageFormat::Json)),
        Some(_) => Err(ToolError::Arguments(format!(
            "{tool}: `{key}` must be \"image\" or \"json\""
        ))),
    }
}

fn validate_max(tool: &str, key: &str, value: Option<u64>) -> Result<(), ToolError> {
    match value {
        Some(0) => Err(ToolError::Arguments(format!(
            "{tool}: `{key}` is a byte count and must be at least 1"
        ))),
        Some(limit) if limit > OUTPUT_MAX_BYTES as u64 => Err(ToolError::Arguments(format!(
            "{tool}: `{key}` is at most {OUTPUT_MAX_BYTES}"
        ))),
        _ => Ok(()),
    }
}

fn next_hint(tool: &str, base: &Map<String, Value>, key: &str, value: Value) -> Value {
    let mut arguments = base.clone();
    arguments.insert(key.to_owned(), value);
    json!({ "tool": tool, "arguments": Value::Object(arguments) })
}

// ── Image answers (`browser.screenshot`, `screen.capture`) ──────────────────────────────────────

fn shape_image(
    name: &str,
    full: bool,
    format: ImageFormat,
    base: &Map<String, Value>,
    text: &str,
) -> Result<CapabilityAnswer, ToolError> {
    let raw: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => return Ok(CapabilityAnswer::plain(text.to_owned())),
    };
    let encoded = match raw.get("data").and_then(Value::as_str) {
        Some(encoded) => encoded,
        None => return Ok(CapabilityAnswer::plain(text.to_owned())),
    };
    let png = BASE64
        .decode(encoded)
        .map_err(|_| ToolError::Internal(format!("{name}: the capture was not valid base64")))?;
    let fitted = fit_image(name, &png, full)?;
    let image_data = BASE64.encode(&fitted.bytes);
    let next = if !full && fitted.scaled {
        next_hint(name, base, "full", json!(true))
    } else {
        Value::Null
    };
    let mut metadata = json!({
        "mime": "image/png",
        "bytes": fitted.bytes.len(),
        "width": fitted.width,
        "height": fitted.height,
        "full": full,
        "scaled": fitted.scaled,
        "truncated": fitted.scaled,
        "next": next,
    });
    if fitted.scaled {
        metadata["original"] = json!({
            "width": fitted.original_width,
            "height": fitted.original_height,
            "bytes": fitted.original_bytes,
        });
    }
    let metadata_text = metadata.to_string();
    match format {
        ImageFormat::Json => {
            let mut body = json!({
                "format": "png",
                "mime": "image/png",
                "data": image_data,
                "bytes": fitted.bytes.len(),
                "width": fitted.width,
                "height": fitted.height,
                "full": full,
                "scaled": fitted.scaled,
                "truncated": fitted.scaled,
                "next": metadata["next"].clone(),
            });
            if fitted.scaled {
                body["original"] = metadata["original"].clone();
            }
            Ok(CapabilityAnswer::plain(body.to_string()))
        }
        ImageFormat::Image => Ok(CapabilityAnswer {
            text: metadata_text.clone(),
            content: Some(vec![
                ContentBlock::image(image_data, "image/png"),
                ContentBlock::text(metadata_text),
            ]),
        }),
    }
}

struct FittedImage {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    scaled: bool,
    original_width: u32,
    original_height: u32,
    original_bytes: usize,
}

/// Enforce the AI-facing image cap: decode only when the capture is over the dimension or byte
/// ceiling, then scale down (area average) and re-encode until it fits.
fn fit_image(tool: &str, png: &[u8], full: bool) -> Result<FittedImage, ToolError> {
    let (width, height) = png_dimensions(png).ok_or_else(|| {
        ToolError::Refused(format!(
            "{tool}: the capture was not a readable PNG image; nothing was returned"
        ))
    })?;
    let (max_side, max_bytes) = if full {
        (IMAGE_FULL_SIDE, IMAGE_FULL_BYTES)
    } else {
        (IMAGE_CAP_SIDE, IMAGE_CAP_BYTES)
    };
    if png.len() <= max_bytes && width <= max_side && height <= max_side {
        return Ok(FittedImage {
            bytes: png.to_vec(),
            width,
            height,
            scaled: false,
            original_width: width,
            original_height: height,
            original_bytes: png.len(),
        });
    }
    let (rgba, source_width, source_height) = decode_png_rgba(png).map_err(|why| {
        ToolError::Refused(format!(
            "{tool}: the capture could not be decoded to fit the image cap: {why}"
        ))
    })?;
    let (mut target_width, mut target_height) =
        bound_dimensions(source_width, source_height, max_side);
    loop {
        let scaled = resize_rgba(
            &rgba,
            source_width,
            source_height,
            target_width,
            target_height,
        );
        let encoded = encode_png(&scaled, target_width, target_height).map_err(|why| {
            ToolError::Refused(format!(
                "{tool}: the capture could not be re-encoded to fit the image cap: {why}"
            ))
        })?;
        if encoded.len() <= max_bytes {
            return Ok(FittedImage {
                bytes: encoded,
                width: target_width,
                height: target_height,
                scaled: true,
                original_width: source_width,
                original_height: source_height,
                original_bytes: png.len(),
            });
        }
        if target_width <= 32 && target_height <= 32 {
            break;
        }
        // Shrink by the square root of the overshoot (bytes scale with area), with a little margin
        // so a noisy image converges in a few rounds instead of one pixel at a time.
        let ratio = ((max_bytes as f64) / (encoded.len() as f64))
            .sqrt()
            .clamp(0.2, 0.92);
        let next_width = ((target_width as f64 * ratio).round() as u32)
            .max(1)
            .min(target_width.saturating_sub(1).max(1));
        let next_height = ((target_height as f64 * ratio).round() as u32)
            .max(1)
            .min(target_height.saturating_sub(1).max(1));
        if next_width == target_width && next_height == target_height {
            break;
        }
        target_width = next_width;
        target_height = next_height;
    }
    Err(ToolError::Refused(format!(
        "{tool}: the capture could not be reduced below the {max_bytes}-byte image cap"
    )))
}

/// Width and height from the PNG IHDR (the 8-byte signature + 4-byte length + `IHDR` + 8 bytes).
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.len() < 24 || bytes[..8] != SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

fn bound_dimensions(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_side {
        return (width.max(1), height.max(1));
    }
    if width >= height {
        let height = ((height as u64 * max_side as u64 + width as u64 / 2) / width as u64).max(1);
        (max_side, height as u32)
    } else {
        let width = ((width as u64 * max_side as u64 + height as u64 / 2) / height as u64).max(1);
        (width as u32, max_side)
    }
}

/// Decode one PNG frame to 8-bit RGBA, accepting the grayscale/colour layouts the normalizer
/// yields (Rgb, Rgba, Grayscale, GrayscaleAlpha).
fn decode_png_rgba(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("the PNG header is unreadable ({error})"))?;
    let mut buffer = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| format!("the PNG frame is unreadable ({error})"))?;
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return Err("the PNG has no pixels".to_owned());
    }
    if (width as usize).saturating_mul(height as usize) > 40_000_000 {
        return Err("the PNG dimensions exceed the safe decode limit".to_owned());
    }
    let raw = &buffer[..info.buffer_size()];
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgba, png::BitDepth::Eight) => rgba.extend_from_slice(raw),
        (png::ColorType::Rgb, png::BitDepth::Eight) => {
            for pixel in raw.chunks_exact(3) {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        (png::ColorType::Grayscale, png::BitDepth::Eight) => {
            for &gray in raw {
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => {
            for pixel in raw.chunks_exact(2) {
                rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
            }
        }
        (color, depth) => {
            return Err(format!(
                "unsupported PNG sample layout {color:?}/{depth:?} after normalization"
            ));
        }
    }
    Ok((rgba, width, height))
}

/// Area-average downscale of RGBA pixels. Destination pixels never upsample: the caller only
/// passes sizes at or below the source, and each destination pixel averages the source rectangle
/// it covers.
fn resize_rgba(
    source: &[u8],
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
) -> Vec<u8> {
    if width == source_width && height == source_height {
        return source.to_vec();
    }
    let mut output = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height {
        let top = (y as u64 * source_height as u64) / height as u64;
        let bottom = (((y as u64 + 1) * source_height as u64 + height as u64 - 1) / height as u64)
            .max(top + 1)
            .min(source_height as u64);
        for x in 0..width {
            let left = (x as u64 * source_width as u64) / width as u64;
            let right = (((x as u64 + 1) * source_width as u64 + width as u64 - 1) / width as u64)
                .max(left + 1)
                .min(source_width as u64);
            let mut sums = [0u64; 4];
            for source_y in top..bottom {
                let row = (source_y as usize) * source_width as usize;
                for source_x in left..right {
                    let index = (row + source_x as usize) * 4;
                    sums[0] += source[index] as u64;
                    sums[1] += source[index + 1] as u64;
                    sums[2] += source[index + 2] as u64;
                    sums[3] += source[index + 3] as u64;
                }
            }
            let count = (bottom - top) * (right - left);
            let index = (y as usize * width as usize + x as usize) * 4;
            for channel in 0..4 {
                output[index + channel] = ((sums[channel] + count / 2) / count) as u8;
            }
        }
    }
    output
}

/// Encode 8-bit RGBA as a PNG, dropping the alpha channel when every pixel is opaque.
fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let opaque = rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(if opaque {
            png::ColorType::Rgb
        } else {
            png::ColorType::Rgba
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Default);
        encoder.set_filter(png::FilterType::Paeth);
        let mut writer = encoder
            .write_header()
            .map_err(|error| format!("the PNG header could not be written ({error})"))?;
        if opaque {
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            for pixel in rgba.chunks_exact(4) {
                rgb.extend_from_slice(&pixel[..3]);
            }
            writer
                .write_image_data(&rgb)
                .map_err(|error| format!("the PNG pixels could not be written ({error})"))?;
        } else {
            writer
                .write_image_data(rgba)
                .map_err(|error| format!("the PNG pixels could not be written ({error})"))?;
        }
        writer
            .finish()
            .map_err(|error| format!("the PNG could not be finished ({error})"))?;
    }
    Ok(output)
}

// ── Output caps ─────────────────────────────────────────────────────────────────────────────────

fn fits_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Cut `text` to at most `cap` bytes, backing up to a UTF-8 boundary; returns the kept prefix.
fn cut_str(text: &str, cap: usize) -> &str {
    &text[..fits_char_boundary(text, cap)]
}

// -- files.read --------------------------------------------------------------------------------

fn shape_files_read(
    name: &str,
    cursor: u64,
    max_bytes: Option<u64>,
    encoding_base64: bool,
    base: &Map<String, Value>,
    text: String,
) -> CapabilityAnswer {
    let cap = max_bytes
        .map(|value| value as usize)
        .unwrap_or(OUTPUT_CAP_BYTES);
    let requested_cursor = cursor as usize;
    let next_metadata =
        |cursor: u64, next_cursor: Option<u64>, bytes: usize, returned_bytes: usize| -> Value {
            let next = next_cursor.map(|next| {
                let mut arguments = base.clone();
                arguments.insert("cursor".to_owned(), json!(next));
                arguments.insert("max_bytes".to_owned(), json!(cap));
                json!({ "tool": name, "arguments": Value::Object(arguments) })
            });
            let mut metadata = json!({
                "truncated": next_cursor.is_some(),
                "bytes": bytes,
                "returned_bytes": returned_bytes,
                "cursor": cursor,
                "next_cursor": next_cursor,
                "max_bytes": cap,
                "next": next,
            });
            if encoding_base64 {
                metadata["encoding"] = json!("base64");
            }
            metadata
        };

    if encoding_base64 {
        let raw = match BASE64.decode(text.as_bytes()) {
            Ok(raw) => raw,
            Err(_) => return CapabilityAnswer::plain(text),
        };
        let total = raw.len();
        let start = requested_cursor.min(total);
        // Each page's base64 must stay within `cap` bytes: a raw slice of 3N bytes encodes to 4N.
        let max_raw = ((cap / 4) * 3).max(3);
        let end = (start + max_raw).min(total);
        let page = BASE64.encode(&raw[start..end]);
        let next_cursor = (end < total).then_some(end as u64);
        if requested_cursor == 0 && next_cursor.is_none() && start == 0 {
            return CapabilityAnswer::plain(page);
        }
        let metadata = next_metadata(requested_cursor as u64, next_cursor, total, end - start);
        let metadata_text = metadata.to_string();
        CapabilityAnswer {
            text: page.clone(),
            content: Some(vec![
                ContentBlock::text(page),
                ContentBlock::text(metadata_text),
            ]),
        }
    } else {
        let total = text.len();
        let mut start = requested_cursor.min(total);
        // A caller-supplied cursor that lands inside a multi-byte character advances to the next
        // character boundary rather than returning invalid UTF-8.
        while start < total && !text.is_char_boundary(start) {
            start += 1;
        }
        let mut end = (start + cap).min(total);
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == start && start < total {
            // A single character longer than the cap still makes progress.
            end = (start + 1).min(total);
            while end < total && !text.is_char_boundary(end) {
                end += 1;
            }
        }
        let page = &text[start..end];
        let next_cursor = (end < total).then_some(end as u64);
        if requested_cursor == 0 && next_cursor.is_none() && start == 0 {
            return CapabilityAnswer::plain(text);
        }
        let metadata = next_metadata(requested_cursor as u64, next_cursor, total, end - start);
        let metadata_text = metadata.to_string();
        CapabilityAnswer {
            text: page.to_owned(),
            content: Some(vec![
                ContentBlock::text(page.to_owned()),
                ContentBlock::text(metadata_text),
            ]),
        }
    }
}

// -- runs.exec ---------------------------------------------------------------------------------

fn shape_runs_exec(
    name: &str,
    max_output_bytes: Option<u64>,
    base: &Map<String, Value>,
    text: String,
) -> CapabilityAnswer {
    let mut answer: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return CapabilityAnswer::plain(text),
    };
    if !cap_exec_output(name, &mut answer, max_output_bytes, base) {
        return CapabilityAnswer::plain(text);
    }
    CapabilityAnswer::plain(answer.to_string())
}

/// Cap `stdout`/`stderr` inside an `ExecResult`-shaped object. Returns whether anything was cut.
/// Non-output fields (`id`, `exit_code`, `timed_out`, `duration_ms`, `history_recorded`,
/// `cancelled`, ...) are never touched.
fn cap_exec_output(
    name: &str,
    value: &mut Value,
    max_output_bytes: Option<u64>,
    base: &Map<String, Value>,
) -> bool {
    let Some(object) = value.as_object_mut() else {
        return false;
    };
    let stdout = object
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let stderr = object
        .get("stderr")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cap = max_output_bytes
        .map(|value| value as usize)
        .unwrap_or(OUTPUT_CAP_BYTES);
    let total = stdout.len() + stderr.len();
    if total <= cap {
        return false;
    }
    let stdout_kept = cut_str(&stdout, cap);
    let stderr_kept = cut_str(&stderr, cap - stdout_kept.len());
    let returned = stdout_kept.len() + stderr_kept.len();
    let next = if cap < OUTPUT_MAX_BYTES {
        Some(next_hint(
            name,
            base,
            "max_output_bytes",
            json!(OUTPUT_MAX_BYTES),
        ))
    } else {
        None
    };
    object.insert("stdout".to_owned(), json!(stdout_kept));
    object.insert("stderr".to_owned(), json!(stderr_kept));
    object.insert("truncated".to_owned(), json!(true));
    object.insert("stdout_bytes".to_owned(), json!(stdout.len()));
    object.insert("stderr_bytes".to_owned(), json!(stderr.len()));
    object.insert("returned_bytes".to_owned(), json!(returned));
    object.insert("cap_bytes".to_owned(), json!(cap));
    object.insert("next".to_owned(), json!(next));
    true
}

/// The executed-failure answer carries the same `ExecResult` facts in `structuredContent`; its
/// `isError` stays true and its message is unchanged, while its output fields are capped.
fn shape_error(name: &str, shaping: Shaping, error: ToolError) -> ToolError {
    match (error, shaping) {
        (
            ToolError::ExecutedFailure { message, mut data },
            Shaping::RunsExec {
                max_output_bytes,
                base,
            },
        ) => {
            cap_exec_output(name, &mut data, max_output_bytes, &base);
            ToolError::ExecutedFailure { message, data }
        }
        (error, _) => error,
    }
}

// -- terminal.read -----------------------------------------------------------------------------

fn shape_terminal_read(
    name: &str,
    requested_cursor: u64,
    explicit_limit: Option<u64>,
    base: &Map<String, Value>,
    text: String,
) -> CapabilityAnswer {
    let answer: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return CapabilityAnswer::plain(text),
    };
    let Some(object) = answer.as_object() else {
        return CapabilityAnswer::plain(text);
    };
    let raw = object
        .get("data_base64")
        .and_then(Value::as_str)
        .and_then(|encoded| BASE64.decode(encoded.as_bytes()).ok())
        .unwrap_or_else(|| {
            object
                .get("data")
                .and_then(Value::as_str)
                .unwrap_or("")
                .as_bytes()
                .to_vec()
        });
    // An explicit `limit` within the safe ceiling is the caller's own page size and is left to
    // the capability. The default cap applies when no limit was named; a limit above the ceiling
    // is clamped and reported with the same hints.
    let (cap, explicit_over) = match explicit_limit {
        Some(limit) if limit > OUTPUT_MAX_BYTES as u64 => (OUTPUT_MAX_BYTES, true),
        Some(_) => return CapabilityAnswer::plain(text),
        None => (OUTPUT_CAP_BYTES, false),
    };
    if raw.len() <= cap {
        return CapabilityAnswer::plain(text);
    }
    let kept = &raw[..cap];
    let new_cursor = requested_cursor.saturating_add(kept.len() as u64);
    let mut arguments = base.clone();
    arguments.insert("cursor".to_owned(), json!(new_cursor));
    if explicit_over {
        arguments.insert("limit".to_owned(), json!(OUTPUT_MAX_BYTES));
    }
    let next = json!({ "tool": name, "arguments": Value::Object(arguments) });
    let mut shaped = object.clone();
    shaped.insert(
        "data".to_owned(),
        json!(String::from_utf8_lossy(kept).into_owned()),
    );
    shaped.insert("data_base64".to_owned(), json!(BASE64.encode(kept)));
    shaped.insert("cursor".to_owned(), json!(new_cursor));
    shaped.insert("truncated".to_owned(), json!(true));
    shaped.insert("returned_bytes".to_owned(), json!(kept.len()));
    shaped.insert("available_bytes".to_owned(), json!(raw.len()));
    shaped.insert("cap_bytes".to_owned(), json!(cap));
    shaped.insert("next_cursor".to_owned(), json!(new_cursor));
    shaped.insert("next".to_owned(), next);
    CapabilityAnswer::plain(Value::Object(shaped).to_string())
}

// -- browser.eval ------------------------------------------------------------------------------

fn shape_browser_eval(
    name: &str,
    max_bytes: Option<u64>,
    base: &Map<String, Value>,
    text: String,
) -> CapabilityAnswer {
    let mut answer: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => return CapabilityAnswer::plain(text),
    };
    let Some(object) = answer.as_object_mut() else {
        return CapabilityAnswer::plain(text);
    };
    let cap = max_bytes
        .map(|value| value as usize)
        .unwrap_or(OUTPUT_CAP_BYTES);
    let next = if cap < OUTPUT_MAX_BYTES {
        Some(next_hint(name, base, "max_bytes", json!(OUTPUT_MAX_BYTES)))
    } else {
        None
    };
    match object.get("value").cloned() {
        Some(Value::String(value)) => {
            if value.len() <= cap {
                return CapabilityAnswer::plain(text);
            }
            let kept = cut_str(&value, cap).to_owned();
            object.insert("value".to_owned(), json!(kept));
            object.insert("truncated".to_owned(), json!(true));
            object.insert("bytes".to_owned(), json!(value.len()));
            object.insert("cap_bytes".to_owned(), json!(cap));
            object.insert("next".to_owned(), json!(next));
        }
        Some(other) => {
            let serialized = other.to_string();
            if serialized.len() <= cap {
                return CapabilityAnswer::plain(text);
            }
            // A non-string value cannot be cut without changing its JSON type: keep its head as a
            // JSON-serialized preview string and mark the answer truncated.
            let preview = cut_str(&serialized, cap).to_owned();
            object.remove("value");
            object.insert("preview".to_owned(), json!(preview));
            object.insert("truncated".to_owned(), json!(true));
            object.insert("bytes".to_owned(), json!(serialized.len()));
            object.insert("cap_bytes".to_owned(), json!(cap));
            object.insert("next".to_owned(), json!(next));
        }
        None => return CapabilityAnswer::plain(text),
    }
    CapabilityAnswer::plain(answer.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shaping_of(tool: &str, arguments: &mut Map<String, Value>) -> Shaping {
        match take_shaping(tool, arguments) {
            Ok(shaping) => shaping,
            Err(_) => panic!("{tool} accepts the shaping arguments"),
        }
    }

    fn shape_with(tool: &str, mut arguments: Map<String, Value>, raw: Value) -> CapabilityAnswer {
        let shaping = shaping_of(tool, &mut arguments);
        // `Value::String` is the raw text answer of a text tool (files.read); every other raw
        // value is the JSON text the capability returned.
        let text = match raw {
            Value::String(text) => text,
            other => other.to_string(),
        };
        match shape(tool, shaping, Ok(text)) {
            Ok(answer) => answer,
            Err(_) => panic!("{tool} shapes the answer"),
        }
    }

    fn block_text(block: &ContentBlock) -> String {
        serde_json::to_value(block).expect("block JSON")["text"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    }

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().expect("an object").clone()
    }

    #[test]
    fn shaping_arguments_are_removed_before_the_capability_and_kept_for_hints() {
        let mut arguments = object(json!({ "target": "tab", "full": false, "format": "json" }));
        let shaping = shaping_of("browser.screenshot", &mut arguments);
        assert_eq!(
            arguments.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["target"],
            "the capability parser never sees full/format: {arguments:?}"
        );
        match shaping {
            Shaping::Image { full, format, base } => {
                assert!(!full);
                assert_eq!(format, ImageFormat::Json);
                assert_eq!(base["target"], "tab");
                assert_eq!(base["format"], "json");
            }
            _ => panic!("browser.screenshot must use image shaping"),
        }

        let mut arguments = object(json!({
            "path": "a.txt",
            "cursor": 9,
            "max_bytes": 4096,
            "encoding": "base64",
        }));
        let shaping = shaping_of("files.read", &mut arguments);
        assert_eq!(
            arguments.len(),
            2,
            "only the real capability arguments remain"
        );
        assert_eq!(arguments["path"], "a.txt");
        assert_eq!(arguments["encoding"], "base64");
        assert!(arguments.get("cursor").is_none(), "cursor is shaping-only");
        assert!(
            arguments.get("max_bytes").is_none(),
            "max_bytes is shaping-only"
        );
        match shaping {
            Shaping::FilesRead {
                cursor,
                max_bytes,
                encoding_base64,
                base,
            } => {
                assert_eq!(cursor, 9);
                assert_eq!(max_bytes, Some(4096));
                assert!(encoding_base64);
                assert_eq!(base["path"], "a.txt");
            }
            _ => panic!("files.read must use page shaping"),
        }

        // `terminal.read`'s cursor and limit are real capability arguments: they stay in place.
        let mut arguments = object(json!({ "id": "s1", "cursor": 3, "limit": 8 }));
        assert!(matches!(
            shaping_of("terminal.read", &mut arguments),
            Shaping::TerminalRead { .. }
        ));
        assert_eq!(arguments["cursor"], 3);
        assert_eq!(arguments["limit"], 8);

        // A plugin tool or a legacy verb is untouched.
        let mut arguments = object(json!({ "name": "world" }));
        assert!(matches!(
            shaping_of("hello.greet", &mut arguments),
            Shaping::None
        ));
        assert_eq!(arguments["name"], "world");
    }

    #[test]
    fn invalid_page_arguments_are_closed_argument_errors_before_the_capability() {
        for (tool, arguments) in [
            ("files.read", json!({ "path": "a", "max_bytes": 0 })),
            ("files.read", json!({ "path": "a", "max_bytes": 1_048_577 })),
            ("files.read", json!({ "path": "a", "cursor": "zero" })),
            (
                "runs.exec",
                json!({ "command": "x", "max_output_bytes": 0 }),
            ),
            (
                "runs.exec",
                json!({ "command": "x", "max_output_bytes": 2_000_000 }),
            ),
            (
                "browser.eval",
                json!({ "target": "t", "expression": "1", "max_bytes": 0 }),
            ),
            (
                "browser.eval",
                json!({ "target": "t", "expression": "1", "max_bytes": 2_000_000 }),
            ),
            (
                "browser.screenshot",
                json!({ "target": "t", "full": "yes" }),
            ),
            (
                "browser.screenshot",
                json!({ "target": "t", "format": "webp" }),
            ),
            ("screen.capture", json!({ "format": 7 })),
        ] {
            let mut map = object(arguments);
            let error = match take_shaping(tool, &mut map) {
                Err(error) => error,
                Ok(_) => panic!("{tool} must refuse the malformed shaping argument"),
            };
            assert!(
                matches!(error, ToolError::Arguments(ref message) if message.starts_with(tool)),
                "{tool} answers a typed argument error naming the tool"
            );
        }
    }

    #[test]
    fn files_read_cursor_inside_a_character_advances_to_a_boundary() {
        // Raw capability answer for `files.read` in text mode is the whole file text.
        let answer = shape_with(
            "files.read",
            object(json!({ "path": "x", "cursor": 1 })),
            json!("€€€"),
        );
        let content = answer.content.expect("a paged answer carries metadata");
        assert_eq!(content.len(), 2);
        assert_eq!(
            block_text(&content[0]),
            "€€",
            "the cursor advances past the split character"
        );
        let metadata: Value =
            serde_json::from_str(&block_text(&content[1])).expect("metadata JSON");
        assert_eq!(metadata["bytes"], 9);
        assert_eq!(metadata["cursor"], 1);
        assert_eq!(metadata["returned_bytes"], 6);
        assert_eq!(metadata["next_cursor"], Value::Null);
        assert_eq!(metadata["truncated"], false);

        // A cursor at the end is an empty page with honest totals, not an error.
        let answer = shape_with(
            "files.read",
            object(json!({ "path": "x", "cursor": 9 })),
            json!("€€€"),
        );
        let content = answer.content.expect("metadata");
        assert_eq!(block_text(&content[0]), "");
        let metadata: Value =
            serde_json::from_str(&block_text(&content[1])).expect("metadata JSON");
        assert_eq!(metadata["bytes"], 9);
        assert_eq!(metadata["returned_bytes"], 0);
        assert_eq!(metadata["next_cursor"], Value::Null);
    }

    #[test]
    fn terminal_read_explicit_limit_above_the_safe_max_is_clamped_with_hints() {
        let raw_text = "z".repeat(1_100_000);
        let raw = json!({
            "data": raw_text,
            "data_base64": BASE64.encode(raw_text.as_bytes()),
            "cursor": 1_100_000,
            "alive": true,
            "exit_code": null,
            "signal": null,
        });
        let answer = shape_with(
            "terminal.read",
            object(json!({ "id": "s1", "cursor": 0, "limit": 2_000_000 })),
            raw,
        );
        let body: Value = serde_json::from_str(&answer.text).expect("terminal JSON");
        assert_eq!(body["data"].as_str().expect("data").len(), OUTPUT_MAX_BYTES);
        assert_eq!(body["truncated"], true);
        assert_eq!(body["cap_bytes"], OUTPUT_MAX_BYTES);
        assert_eq!(body["returned_bytes"], OUTPUT_MAX_BYTES);
        assert_eq!(body["cursor"], OUTPUT_MAX_BYTES);
        assert_eq!(body["next_cursor"], OUTPUT_MAX_BYTES);
        assert_eq!(body["next"]["tool"], "terminal.read");
        assert_eq!(body["next"]["arguments"]["limit"], OUTPUT_MAX_BYTES);
        assert_eq!(body["next"]["arguments"]["cursor"], OUTPUT_MAX_BYTES);
        assert_eq!(body["alive"], true, "non-output fields are preserved");
        assert_eq!(body["exit_code"], Value::Null);

        // An explicit limit within the ceiling is the caller's own page: untouched.
        let raw = json!({
            "data": "abc",
            "data_base64": BASE64.encode(b"abc"),
            "cursor": 3,
            "alive": true,
            "exit_code": null,
            "signal": null,
        });
        let answer = shape_with(
            "terminal.read",
            object(json!({ "id": "s1", "cursor": 0, "limit": 3 })),
            raw.clone(),
        );
        assert_eq!(answer.text, raw.to_string());
    }

    #[test]
    fn runs_exec_cap_shares_the_page_between_stdout_and_stderr_and_keeps_other_fields() {
        let raw = json!({
            "id": "run-1",
            "exit_code": 0,
            "stdout": "a".repeat(40_000),
            "stderr": "b".repeat(40_000),
            "truncated": false,
            "timed_out": false,
            "duration_ms": 3,
            "history_recorded": true,
        });
        let answer = shape_with(
            "runs.exec",
            object(json!({ "command": "x", "shell": true })),
            raw.clone(),
        );
        let body: Value = serde_json::from_str(&answer.text).expect("run JSON");
        assert_eq!(body["stdout"].as_str().expect("stdout").len(), 40_000);
        assert_eq!(
            body["stderr"].as_str().expect("stderr").len(),
            OUTPUT_CAP_BYTES - 40_000
        );
        assert_eq!(body["stdout_bytes"], 40_000);
        assert_eq!(body["stderr_bytes"], 40_000);
        assert_eq!(body["returned_bytes"], OUTPUT_CAP_BYTES);
        assert_eq!(body["cap_bytes"], OUTPUT_CAP_BYTES);
        assert_eq!(body["truncated"], true);
        assert_eq!(
            body["next"]["arguments"]["max_output_bytes"],
            OUTPUT_MAX_BYTES
        );
        assert_eq!(body["id"], "run-1", "non-output fields are never cut");
        assert_eq!(body["exit_code"], 0);
        assert_eq!(body["duration_ms"], 3);
        assert_eq!(body["history_recorded"], true);
        assert_eq!(body["timed_out"], false);

        // A run output within the page is byte-identical passthrough.
        let small = json!({
            "id": "run-2",
            "exit_code": 0,
            "stdout": "hi\n",
            "stderr": "",
            "truncated": false,
            "timed_out": false,
            "duration_ms": 1,
            "history_recorded": true,
        });
        let answer = shape_with(
            "runs.exec",
            object(json!({ "command": "x" })),
            small.clone(),
        );
        assert_eq!(answer.text, small.to_string());

        // At the safe ceiling there is no larger request to hint at: next is null, and the
        // non-output fields survive while the output is capped at 1 MiB.
        let raw = json!({
            "id": "run-3",
            "exit_code": 0,
            "stdout": "a".repeat(1_100_000),
            "stderr": "",
            "truncated": false,
            "timed_out": false,
            "duration_ms": 9,
            "history_recorded": true,
        });
        let answer = shape_with(
            "runs.exec",
            object(json!({ "command": "x", "max_output_bytes": OUTPUT_MAX_BYTES })),
            raw,
        );
        let body: Value = serde_json::from_str(&answer.text).expect("run JSON");
        assert_eq!(
            body["stdout"].as_str().expect("stdout").len(),
            OUTPUT_MAX_BYTES
        );
        assert_eq!(body["cap_bytes"], OUTPUT_MAX_BYTES);
        assert_eq!(body["next"], Value::Null);
        assert_eq!(body["id"], "run-3");
    }

    #[test]
    fn browser_eval_truncates_strings_and_previews_non_string_values() {
        let raw = json!({ "type": "object", "value": { "a": 1 } });
        let answer = shape_with(
            "browser.eval",
            object(json!({ "target": "t", "expression": "x" })),
            raw.clone(),
        );
        assert_eq!(answer.text, raw.to_string(), "a small value is unchanged");

        // A non-string value over the cap cannot be cut in place: the head is a serialized preview
        // string, the type is kept, and the next hint names the larger request.
        let array: Vec<Value> = (0..20_000).map(|value| json!(value)).collect();
        let raw = json!({ "type": "object", "value": array });
        let serialized_len = raw["value"].to_string().len();
        assert!(serialized_len > OUTPUT_CAP_BYTES);
        let answer = shape_with(
            "browser.eval",
            object(json!({ "target": "t", "expression": "x" })),
            raw,
        );
        let body: Value = serde_json::from_str(&answer.text).expect("eval JSON");
        assert_eq!(body["type"], "object");
        assert!(
            body.get("value").is_none(),
            "the oversized value is replaced: {body}"
        );
        let preview = body["preview"].as_str().expect("preview");
        assert!(preview.len() <= OUTPUT_CAP_BYTES);
        assert!(body["bytes"].as_u64().expect("bytes") >= serialized_len as u64);
        assert_eq!(body["truncated"], true);
        assert_eq!(body["next"]["arguments"]["max_bytes"], OUTPUT_MAX_BYTES);
        assert_eq!(body["next"]["arguments"]["expression"], "x");

        // A string value is cut directly and keeps its type.
        let raw = json!({ "type": "string", "value": "v".repeat(100_000) });
        let answer = shape_with(
            "browser.eval",
            object(json!({ "target": "t", "expression": "x" })),
            raw,
        );
        let body: Value = serde_json::from_str(&answer.text).expect("eval JSON");
        assert_eq!(body["type"], "string");
        assert_eq!(
            body["value"].as_str().expect("value").len(),
            OUTPUT_CAP_BYTES
        );
        assert_eq!(body["bytes"], 100_000);
        assert_eq!(body["truncated"], true);

        // An explicit page at the ceiling holds a value up to 1 MiB; next is null.
        let raw = json!({ "type": "string", "value": "v".repeat(200_000) });
        let answer = shape_with(
            "browser.eval",
            object(json!({ "target": "t", "expression": "x", "max_bytes": 200_000 })),
            raw.clone(),
        );
        assert_eq!(
            answer.text,
            raw.to_string(),
            "the whole value fits the explicit page"
        );
    }

    #[test]
    fn failed_run_answers_stay_failures_with_capped_structured_output() {
        let shaping = shaping_of("runs.exec", &mut object(json!({ "command": "x" })));
        let error = ToolError::ExecutedFailure {
            message: "runs.exec: the command exited with code 1".to_owned(),
            data: json!({
                "id": "run-f",
                "exit_code": 1,
                "stdout": "o".repeat(100_000),
                "stderr": "",
                "truncated": false,
                "timed_out": false,
                "duration_ms": 5,
                "history_recorded": true,
            }),
        };
        match shape("runs.exec", shaping, Err(error)) {
            Err(ToolError::ExecutedFailure { message, data }) => {
                assert_eq!(message, "runs.exec: the command exited with code 1");
                assert_eq!(data["id"], "run-f");
                assert_eq!(data["exit_code"], 1, "non-output fields survive");
                assert_eq!(
                    data["stdout"].as_str().expect("stdout").len(),
                    OUTPUT_CAP_BYTES
                );
                assert_eq!(data["stdout_bytes"], 100_000);
                assert_eq!(data["truncated"], true);
                assert_eq!(data["next"]["tool"], "runs.exec");
            }
            _ => panic!("a failed run must stay an executed failure"),
        }

        // Other errors are not media and pass through untouched.
        let shaping = shaping_of(
            "browser.eval",
            &mut object(json!({ "target": "t", "expression": "1" })),
        );
        match shape(
            "browser.eval",
            shaping,
            Err(ToolError::Refused(
                "browser.eval: refused-sentinel".to_owned(),
            )),
        ) {
            Err(ToolError::Refused(message)) => {
                assert_eq!(message, "browser.eval: refused-sentinel");
            }
            _ => panic!("a refusal must stay the same refusal"),
        }
    }
}
