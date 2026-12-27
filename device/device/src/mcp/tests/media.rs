//! Media content blocks and output caps through the real MCP surface.

use super::super::*;
use super::fixture::*;
use super::helpers::*;
use rmcp::model::{CallToolResult, ContentBlock};

/// The metadata block of an image answer or a paged text answer.
fn metadata_of(message: &Value) -> Value {
    let content = message["result"]["content"]
        .as_array()
        .unwrap_or_else(|| panic!("answer carries content blocks: {message}"));
    let text = content
        .last()
        .and_then(|block| block["text"].as_str())
        .unwrap_or_else(|| panic!("the last block is JSON metadata: {message}"));
    serde_json::from_str(text).unwrap_or_else(|error| panic!("metadata JSON ({error}): {text}"))
}

/// A deterministic noisy RGB PNG: incompressible enough to exercise the byte cap and with
/// controllable dimensions for the dimension cap.
fn noise_png(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    let mut state: u32 = 0x9E37_79B9;
    for _ in 0..width as usize * height as usize {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        pixels.push((state >> 24) as u8);
        pixels.push((state >> 16) as u8);
        pixels.push((state >> 8) as u8);
    }
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().expect("fixture PNG header");
        writer
            .write_image_data(&pixels)
            .expect("fixture PNG pixels");
        writer.finish().expect("fixture PNG finish");
    }
    output
}

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "a PNG signature");
    (
        u32::from_be_bytes(bytes[16..20].try_into().expect("width")),
        u32::from_be_bytes(bytes[20..24].try_into().expect("height")),
    )
}

/// Shape one raw capability answer exactly as the MCP finish path does, and return the wire
/// `CallToolResult` JSON a client receives.
fn wire_answer(tool: &str, arguments: Value, raw: Value) -> Value {
    wire_answer_on(tool, arguments, raw, crate::mcp::media::Transport::Local)
}

/// The same wire shape with an explicit transport (group vs local AI door).
fn wire_answer_on(
    tool: &str,
    arguments: Value,
    raw: Value,
    transport: crate::mcp::media::Transport,
) -> Value {
    let mut arguments = arguments
        .as_object()
        .unwrap_or_else(|| panic!("arguments are an object: {arguments}"))
        .clone();
    let shaping = match crate::mcp::media::take_shaping(tool, &mut arguments) {
        Ok(shaping) => shaping,
        Err(_) => panic!("{tool} accepts the shaping arguments"),
    };
    let answer = match crate::mcp::media::shape(tool, shaping, Ok(raw.to_string()), transport) {
        Ok(answer) => answer,
        Err(_) => panic!("{tool} shapes the answer"),
    };
    let content = match answer.content {
        Some(blocks) => blocks,
        None => vec![ContentBlock::text(answer.text)],
    };
    serde_json::to_value(CallToolResult::success(content)).expect("the MCP result serializes")
}

fn image_meta(answer: &Value) -> Value {
    let content = answer["content"]
        .as_array()
        .unwrap_or_else(|| panic!("an image answer has content blocks: {answer}"));
    let text = content
        .last()
        .and_then(|block| block["text"].as_str())
        .unwrap_or_else(|| panic!("the image answer has a metadata text block: {answer}"));
    serde_json::from_str(text).expect("image metadata is JSON")
}

#[test]
fn screenshot_and_screen_capture_answer_with_mcp_image_blocks_and_json_fallback() {
    let png = noise_png(120, 80);
    let encoded = BASE64.encode(&png);

    // browser.screenshot's raw capability answer: base64 PNG, no dimensions in its JSON.
    let raw_shot = json!({ "format": "png", "data": encoded, "bytes": png.len() });
    let answer = wire_answer(
        "browser.screenshot",
        json!({ "target": "t1" }),
        raw_shot.clone(),
    );
    let content = answer["content"].as_array().expect("content blocks");
    assert_eq!(
        content.len(),
        2,
        "one image block plus one metadata block: {answer}"
    );
    assert_eq!(content[0]["type"], "image", "{answer}");
    assert_eq!(content[0]["mimeType"], "image/png", "{answer}");
    assert_eq!(
        content[0]["data"],
        encoded.as_str(),
        "base64 lives in the image block"
    );
    let metadata = image_meta(&answer);
    assert_eq!(metadata["mime"], "image/png", "{metadata}");
    assert_eq!(metadata["bytes"], png.len(), "{metadata}");
    assert_eq!(metadata["width"], 120, "{metadata}");
    assert_eq!(metadata["height"], 80, "{metadata}");
    assert_eq!(metadata["full"], false, "{metadata}");
    assert_eq!(metadata["scaled"], false, "{metadata}");
    assert_eq!(metadata["truncated"], false, "{metadata}");
    assert_eq!(metadata["next"], Value::Null, "{metadata}");
    assert!(
        !content[1]["text"]
            .as_str()
            .expect("metadata text")
            .contains(&encoded),
        "no base64 in the metadata block: {answer}"
    );

    // format:"json" is the single-text-block fallback for non-vision clients.
    let answer = wire_answer(
        "browser.screenshot",
        json!({ "target": "t1", "format": "json" }),
        raw_shot,
    );
    let content = answer["content"].as_array().expect("content blocks");
    assert_eq!(
        content.len(),
        1,
        "the JSON fallback is one text block: {answer}"
    );
    assert_eq!(content[0]["type"], "text", "{answer}");
    let body: Value =
        serde_json::from_str(content[0]["text"].as_str().expect("JSON text")).expect("JSON");
    assert_eq!(body["format"], "png", "{body}");
    assert_eq!(body["mime"], "image/png", "{body}");
    assert_eq!(body["data"], encoded.as_str(), "{body}");
    assert_eq!(body["bytes"], png.len(), "{body}");
    assert_eq!(body["width"], 120, "{body}");
    assert_eq!(body["height"], 80, "{body}");

    // screen.capture's raw capability answer carries width/height and takes the same shape.
    let raw_capture = json!({
        "format": "png",
        "data": encoded,
        "width": 120,
        "height": 80,
    });
    let answer = wire_answer("screen.capture", json!({}), raw_capture);
    assert_eq!(answer["content"][0]["type"], "image", "{answer}");
    assert_eq!(answer["content"][0]["mimeType"], "image/png", "{answer}");
    let metadata = image_meta(&answer);
    assert_eq!(metadata["mime"], "image/png", "{metadata}");
    assert_eq!(metadata["width"], 120, "{metadata}");
    assert_eq!(metadata["height"], 80, "{metadata}");
    assert_eq!(metadata["scaled"], false, "{metadata}");

    // browser.cast is not an image-block AI tool: its raw answer keeps the legacy JSON text.
    let mut args = json!({ "target": "t1" })
        .as_object()
        .expect("object")
        .clone();
    match crate::mcp::media::take_shaping("browser.cast", &mut args) {
        Ok(crate::mcp::media::Shaping::None) => {}
        _ => panic!("browser.cast keeps the legacy path, not an image answer"),
    }
}

#[test]
fn large_captures_are_scaled_under_the_default_cap_and_full_opts_out() {
    // Dimension cap: 1300x100 is over the 1280 px default side but well under the byte cap.
    let wide = noise_png(1300, 100);
    assert!(
        wide.len() < 512 * 1024,
        "the fixture is under the byte cap so only dimensions force scaling: {} bytes",
        wide.len()
    );
    let raw = json!({ "format": "png", "data": BASE64.encode(&wide), "bytes": wide.len() });
    let answer = wire_answer(
        "browser.screenshot",
        json!({ "target": "tab-7" }),
        raw.clone(),
    );
    assert_eq!(answer["content"][0]["type"], "image", "{answer}");
    let metadata = image_meta(&answer);
    assert_eq!(metadata["scaled"], true, "{metadata}");
    assert_eq!(metadata["truncated"], true, "{metadata}");
    assert_eq!(metadata["full"], false, "{metadata}");
    assert_eq!(metadata["width"], 1280, "{metadata}");
    assert_eq!(
        metadata["height"], 98,
        "aspect ratio is preserved: {metadata}"
    );
    assert_eq!(metadata["original"]["width"], 1300, "{metadata}");
    assert_eq!(metadata["original"]["height"], 100, "{metadata}");
    assert_eq!(metadata["original"]["bytes"], wide.len(), "{metadata}");
    assert_eq!(metadata["next"]["tool"], "browser.screenshot", "{metadata}");
    assert_eq!(metadata["next"]["arguments"]["full"], true, "{metadata}");
    assert_eq!(
        metadata["next"]["arguments"]["target"], "tab-7",
        "{metadata}"
    );
    let image_bytes = BASE64
        .decode(answer["content"][0]["data"].as_str().expect("image data"))
        .expect("base64 image");
    assert_eq!(png_dimensions(&image_bytes), (1280, 98));
    assert_eq!(metadata["bytes"], image_bytes.len(), "{metadata}");

    // full:true opts into the larger capture and leaves a 1300x100 image untouched.
    let full = wire_answer(
        "browser.screenshot",
        json!({ "target": "tab-7", "full": true }),
        raw,
    );
    let metadata = image_meta(&full);
    assert_eq!(metadata["full"], true, "{metadata}");
    assert_eq!(metadata["scaled"], false, "{metadata}");
    assert_eq!(metadata["width"], 1300, "{metadata}");
    assert_eq!(metadata["height"], 100, "{metadata}");
    assert_eq!(metadata["bytes"], wide.len(), "{metadata}");
    assert_eq!(metadata["next"], Value::Null, "{metadata}");
    let image_bytes = BASE64
        .decode(full["content"][0]["data"].as_str().expect("image data"))
        .expect("base64 image");
    assert_eq!(image_bytes, wide, "full keeps the original PNG bytes");

    // Byte cap: 800x700 noise is within the dimension bound but over 512 KiB, so it is scaled
    // until the encoded PNG fits; the answer still fits the 1 MiB group MCP frame.
    let bulky = noise_png(800, 700);
    assert!(
        bulky.len() > 512 * 1024,
        "the fixture is over the default byte cap: {} bytes",
        bulky.len()
    );
    let raw = json!({
        "format": "png",
        "data": BASE64.encode(&bulky),
        "width": 800,
        "height": 700,
    });
    let answer = wire_answer("screen.capture", json!({}), raw);
    let metadata = image_meta(&answer);
    assert_eq!(metadata["scaled"], true, "{metadata}");
    assert_eq!(metadata["truncated"], true, "{metadata}");
    assert_eq!(metadata["full"], false, "{metadata}");
    let bytes = metadata["bytes"].as_u64().expect("bytes") as usize;
    assert!(
        bytes <= 512 * 1024,
        "the default image cap holds: {metadata}"
    );
    let image_bytes = BASE64
        .decode(answer["content"][0]["data"].as_str().expect("image data"))
        .expect("base64 image");
    assert_eq!(image_bytes.len(), bytes, "{metadata}");
    assert_eq!(
        png_dimensions(&image_bytes),
        (
            metadata["width"].as_u64().expect("width") as u32,
            metadata["height"].as_u64().expect("height") as u32,
        )
    );
    assert!(
        metadata["original"]["width"] == 800 && metadata["original"]["height"] == 700,
        "{metadata}"
    );
    let wire = serde_json::to_vec(&CallToolResult::success(vec![
        ContentBlock::image(
            answer["content"][0]["data"].as_str().expect("image data"),
            "image/png",
        ),
        ContentBlock::text(
            answer["content"][1]["text"]
                .as_str()
                .expect("metadata text"),
        ),
    ]))
    .expect("the MCP result serializes");
    assert!(
        wire.len() < 1024 * 1024,
        "a default image answer fits the 1 MiB group MCP frame: {} bytes",
        wire.len()
    );

    // The JSON fallback carries the same scaled metadata and hints beside the base64 data.
    let raw = json!({
        "format": "png",
        "data": BASE64.encode(&wide),
        "width": 1300,
        "height": 100,
    });
    let answer = wire_answer("screen.capture", json!({ "format": "json" }), raw);
    assert_eq!(answer["content"].as_array().expect("blocks").len(), 1);
    let body: Value =
        serde_json::from_str(answer["content"][0]["text"].as_str().expect("JSON text"))
            .expect("JSON");
    assert_eq!(body["scaled"], true, "{body}");
    assert_eq!(body["width"], 1280, "{body}");
    assert_eq!(body["height"], 98, "{body}");
    assert_eq!(body["next"]["tool"], "screen.capture", "{body}");
    assert_eq!(body["next"]["arguments"]["full"], true, "{body}");
    assert_eq!(body["next"]["arguments"]["format"], "json", "{body}");
}

#[tokio::test]
async fn files_read_pages_by_default_and_explicit_max_bytes_retrieves_more() {
    let device = start("mcp-media-files").await;
    let content = "a".repeat(200_000);
    fs::write(device.config.files_root.join("big.txt"), &content).expect("the fixture is writable");
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let first = client
        .call("files.read", json!({ "path": "big.txt" }))
        .await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let blocks = first["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(blocks.len(), 2, "the page plus its metadata block: {first}");
    let page = blocks[0]["text"].as_str().expect("the page text");
    assert_eq!(page.len(), 64 * 1024, "the default page is 64 KiB");
    let metadata = metadata_of(&first);
    assert_eq!(metadata["truncated"], true, "{metadata}");
    assert_eq!(metadata["bytes"], 200_000, "{metadata}");
    assert_eq!(metadata["returned_bytes"], 65_536, "{metadata}");
    assert_eq!(metadata["cursor"], 0, "{metadata}");
    assert_eq!(metadata["next_cursor"], 65_536, "{metadata}");
    assert_eq!(metadata["max_bytes"], 65_536, "{metadata}");
    assert_eq!(metadata["next"]["tool"], "files.read", "{metadata}");
    assert_eq!(
        metadata["next"]["arguments"]["cursor"], 65_536,
        "{metadata}"
    );
    assert_eq!(
        metadata["next"]["arguments"]["max_bytes"], 65_536,
        "{metadata}"
    );
    assert_eq!(
        metadata["next"]["arguments"]["path"], "big.txt",
        "{metadata}"
    );

    // Follow the `next` hints until the whole file has been read.
    let mut collected = page.to_owned();
    let mut metadata = metadata;
    let mut pages = 1;
    while metadata["next_cursor"].is_u64() {
        pages += 1;
        assert!(
            pages < 10,
            "the file pages in a small number of steps: {metadata}"
        );
        let next = client
            .call("files.read", metadata["next"]["arguments"].clone())
            .await;
        assert_eq!(next["result"]["isError"], false, "{next}");
        let blocks = next["result"]["content"]
            .as_array()
            .expect("content blocks");
        collected.push_str(blocks[0]["text"].as_str().expect("the page text"));
        metadata = metadata_of(&next);
        assert_eq!(
            metadata["truncated"],
            metadata["next_cursor"].is_u64(),
            "{metadata}"
        );
    }
    assert_eq!(
        collected, content,
        "the pages reassemble the file byte for byte"
    );
    assert_eq!(
        metadata["returned_bytes"],
        200_000 - 3 * 65_536,
        "{metadata}"
    );
    assert_eq!(metadata["next"], Value::Null, "{metadata}");

    // An explicit larger request returns the whole file in one plain text block (no hints).
    let whole = client
        .call(
            "files.read",
            json!({ "path": "big.txt", "max_bytes": 200_000 }),
        )
        .await;
    assert_eq!(whole["result"]["isError"], false, "{whole}");
    let blocks = whole["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(
        blocks.len(),
        1,
        "a page holding the whole file needs no metadata: {whole}"
    );
    assert_eq!(blocks[0]["text"].as_str().expect("text"), content);

    // The safe ceiling and the minimum are enforced by the schema (-32602).
    let over = client
        .call_raw(
            "files.read",
            json!({ "path": "big.txt", "max_bytes": 1_048_577 }),
        )
        .await;
    assert_eq!(over["error"]["code"], -32602, "{over}");
    let zero = client
        .call_raw("files.read", json!({ "path": "big.txt", "max_bytes": 0 }))
        .await;
    assert_eq!(zero["error"]["code"], -32602, "{zero}");
    let negative = client
        .call_raw("files.read", json!({ "path": "big.txt", "cursor": -1 }))
        .await;
    assert_eq!(negative["error"]["code"], -32602, "{negative}");
}

#[tokio::test]
async fn files_read_base64_pages_decode_and_utf8_cuts_stay_on_character_boundaries() {
    let device = start("mcp-media-files-enc").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // Three-byte characters: the 64 KiB cut lands inside a character and must back up.
    let text = "€".repeat(30_000);
    assert_eq!(text.len(), 90_000);
    fs::write(device.config.files_root.join("euro.txt"), &text).expect("fixture");
    let first = client
        .call("files.read", json!({ "path": "euro.txt" }))
        .await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let blocks = first["result"]["content"]
        .as_array()
        .expect("content blocks");
    let page = blocks[0]["text"].as_str().expect("page text");
    assert_eq!(
        page.len(),
        65_535,
        "the cut backs up to a character boundary"
    );
    assert!(text.starts_with(page));
    let metadata = metadata_of(&first);
    assert_eq!(metadata["bytes"], 90_000, "{metadata}");
    assert_eq!(metadata["next_cursor"], 65_535, "{metadata}");
    let rest = client
        .call("files.read", metadata["next"]["arguments"].clone())
        .await;
    assert_eq!(rest["result"]["isError"], false, "{rest}");
    let rest_blocks = rest["result"]["content"]
        .as_array()
        .expect("content blocks");
    let rest_page = rest_blocks[0]["text"].as_str().expect("page text");
    assert_eq!(page.len() + rest_page.len(), 90_000);
    assert_eq!(format!("{page}{rest_page}"), text);
    let rest_metadata = metadata_of(&rest);
    assert_eq!(rest_metadata["truncated"], false, "{rest_metadata}");
    assert_eq!(rest_metadata["next"], Value::Null, "{rest_metadata}");

    // Base64 reads page raw bytes: each page's encoded text stays within the cap and decodes
    // cleanly, and the cursors reassemble the original bytes.
    let raw: Vec<u8> = (0..100_000u32).map(|value| (value % 251) as u8).collect();
    fs::write(device.config.files_root.join("blob.bin"), &raw).expect("fixture");
    let first = client
        .call(
            "files.read",
            json!({ "path": "blob.bin", "encoding": "base64" }),
        )
        .await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let blocks = first["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(blocks.len(), 2, "{first}");
    let encoded_page = blocks[0]["text"].as_str().expect("base64 page");
    assert!(
        encoded_page.len() <= 65_536,
        "the encoded text stays within the cap: {}",
        encoded_page.len()
    );
    let metadata = metadata_of(&first);
    assert_eq!(metadata["encoding"], "base64", "{metadata}");
    assert_eq!(metadata["truncated"], true, "{metadata}");
    assert_eq!(
        metadata["returned_bytes"], 49_152,
        "cap/4*3 raw bytes per page: {metadata}"
    );
    assert_eq!(metadata["next_cursor"], 49_152, "{metadata}");
    let mut decoded = BASE64.decode(encoded_page).expect("the page decodes");
    let mut metadata = metadata;
    let mut pages = 1;
    while metadata["next_cursor"].is_u64() {
        pages += 1;
        assert!(pages < 10);
        let next = client
            .call("files.read", metadata["next"]["arguments"].clone())
            .await;
        assert_eq!(next["result"]["isError"], false, "{next}");
        let blocks = next["result"]["content"]
            .as_array()
            .expect("content blocks");
        let chunk = BASE64
            .decode(blocks[0]["text"].as_str().expect("base64 page"))
            .expect("the page decodes");
        decoded.extend_from_slice(&chunk);
        metadata = metadata_of(&next);
    }
    assert_eq!(
        decoded, raw,
        "the base64 pages reassemble the original bytes"
    );
    assert_eq!(metadata["truncated"], false, "{metadata}");

    // An explicit 1 MiB page returns the whole binary file as one plain base64 block.
    let whole = client
        .call(
            "files.read",
            json!({ "path": "blob.bin", "encoding": "base64", "max_bytes": 1_048_576 }),
        )
        .await;
    assert_eq!(whole["result"]["isError"], false, "{whole}");
    let blocks = whole["result"]["content"]
        .as_array()
        .expect("content blocks");
    assert_eq!(blocks.len(), 1, "{whole}");
    assert_eq!(
        BASE64
            .decode(blocks[0]["text"].as_str().expect("base64"))
            .expect("decode"),
        raw
    );
}

#[cfg(unix)]
#[tokio::test]
async fn runs_exec_caps_default_output_and_explicit_request_retrieves_more() {
    let device = start("mcp-media-runs").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let command = "yes x | head -c 200000";

    let first = client
        .call("runs.exec", json!({ "command": command, "shell": true }))
        .await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let body = json_of(&first);
    assert_eq!(body["exit_code"], 0, "{body}");
    assert_eq!(body["stdout"].as_str().expect("stdout").len(), 65_536);
    assert_eq!(body["stderr"], "", "{body}");
    assert_eq!(body["truncated"], true, "{body}");
    assert_eq!(body["stdout_bytes"], 200_000, "{body}");
    assert_eq!(body["stderr_bytes"], 0, "{body}");
    assert_eq!(body["returned_bytes"], 65_536, "{body}");
    assert_eq!(body["cap_bytes"], 65_536, "{body}");
    assert_eq!(
        body["next"],
        Value::Null,
        "a cut run offers no re-run hint (M1): {body}"
    );
    assert!(
        body["note"]
            .as_str()
            .is_some_and(|note| note.contains("files.read") && note.contains("no next")),
        "the note redirects to a file instead of re-running: {body}"
    );
    assert!(
        !body.to_string().contains("max_output_bytes"),
        "no next hint echoes the command arguments: {body}"
    );
    // Non-output fields are intact.
    assert!(
        body["id"].as_str().is_some_and(|id| !id.is_empty()),
        "{body}"
    );
    assert!(body["duration_ms"].is_u64(), "{body}");
    assert_eq!(body["timed_out"], false, "{body}");
    assert_eq!(body["history_recorded"], true, "{body}");

    // An explicit larger page within the safe ceiling returns more and is not marked cut.
    let more = client
        .call(
            "runs.exec",
            json!({ "command": command, "shell": true, "max_output_bytes": 200_000 }),
        )
        .await;
    assert_eq!(more["result"]["isError"], false, "{more}");
    let body = json_of(&more);
    assert_eq!(body["exit_code"], 0, "{body}");
    assert_eq!(body["stdout"].as_str().expect("stdout").len(), 200_000);
    assert_eq!(
        body["truncated"], false,
        "the whole output fits the requested page: {body}"
    );
    assert!(
        body.get("next").is_none(),
        "no hint when nothing was cut: {body}"
    );

    // Over the ceiling and zero are schema-invalid (-32602) before any process starts.
    let over = client
        .call_raw(
            "runs.exec",
            json!({ "command": "true", "shell": true, "max_output_bytes": 1_048_577 }),
        )
        .await;
    assert_eq!(over["error"]["code"], -32602, "{over}");
    let zero = client
        .call_raw(
            "runs.exec",
            json!({ "command": "true", "shell": true, "max_output_bytes": 0 }),
        )
        .await;
    assert_eq!(zero["error"]["code"], -32602, "{zero}");
}

#[cfg(unix)]
#[tokio::test]
async fn runs_exec_failure_keeps_is_error_and_structured_content_while_capping_output() {
    let device = start("mcp-media-runs-fail").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let command = "yes e | head -c 100000 >&2; exit 3";

    let failed = client
        .call("runs.exec", json!({ "command": command, "shell": true }))
        .await;
    assert_eq!(
        failed["result"]["isError"], true,
        "a non-zero exit stays a failure: {failed}"
    );
    let structured = &failed["result"]["structuredContent"];
    assert_eq!(structured["exit_code"], 3, "{failed}");
    assert!(
        structured["id"].as_str().is_some_and(|id| !id.is_empty()),
        "{failed}"
    );
    assert_eq!(structured["stdout"], "", "{failed}");
    let stderr = structured["stderr"].as_str().expect("stderr");
    assert_eq!(stderr.len(), 65_536, "stderr is capped at the default page");
    assert_eq!(structured["stderr_bytes"], 100_000, "{failed}");
    assert_eq!(structured["returned_bytes"], 65_536, "{failed}");
    assert_eq!(structured["cap_bytes"], 65_536, "{failed}");
    assert_eq!(structured["truncated"], true, "{failed}");
    assert_eq!(
        structured["next"],
        Value::Null,
        "a cut failed run offers no re-run hint: {failed}"
    );
    assert!(
        structured["note"]
            .as_str()
            .is_some_and(|note| note.contains("files.read")),
        "the failure note redirects to a file: {failed}"
    );
    assert_eq!(structured["timed_out"], false, "{failed}");
    assert_eq!(structured["history_recorded"], true, "{failed}");
    let message = text_of(&failed);
    assert!(
        message.contains("runs.exec"),
        "the failure text names the tool: {message}"
    );
    assert!(
        message.contains("exited 3"),
        "the failure text names the exit: {message}"
    );

    // An explicit larger page retrieves the whole stderr while the failure stays a failure.
    let failed = client
        .call(
            "runs.exec",
            json!({ "command": command, "shell": true, "max_output_bytes": 200_000 }),
        )
        .await;
    assert_eq!(failed["result"]["isError"], true, "{failed}");
    let structured = &failed["result"]["structuredContent"];
    assert_eq!(structured["exit_code"], 3, "{failed}");
    assert_eq!(
        structured["stderr"].as_str().expect("stderr").len(),
        100_000,
        "the explicit page carries the whole stderr: {failed}"
    );
    assert_eq!(structured["truncated"], false, "{failed}");
    assert!(structured.get("next").is_none(), "{failed}");
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_read_caps_default_output_and_next_hint_continues() {
    let device = start("mcp-media-terminal").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let created = client
        .call(
            "terminal.create",
            json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let id = json_of(&created)["id"].as_str().expect("id").to_owned();
    let written = client
        .call(
            "terminal.write",
            json!({ "id": id, "data": "yes y | head -c 200000\n" }),
        )
        .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    let deadline = Instant::now() + Duration::from_secs(12);
    let mut collected = String::new();
    let mut cursor = 0u64;
    let mut saw_cap = false;
    while Instant::now() < deadline {
        let read = client
            .call(
                "terminal.read",
                json!({ "id": id, "cursor": cursor, "wait_ms": 100 }),
            )
            .await;
        assert_eq!(read["result"]["isError"], false, "{read}");
        let body = json_of(&read);
        assert_eq!(body["alive"], true, "{body}");
        assert_eq!(body["exit_code"], Value::Null, "{body}");
        assert_eq!(body["signal"], Value::Null, "{body}");
        let data = body["data"].as_str().expect("data");
        let decoded = BASE64
            .decode(body["data_base64"].as_str().expect("data_base64"))
            .expect("data_base64 decodes");
        assert_eq!(
            decoded,
            data.as_bytes(),
            "both encodings carry the same page bytes"
        );
        if body.get("truncated").is_some() {
            assert_eq!(body["truncated"], true, "{body}");
            assert_eq!(data.len(), 65_536, "the default terminal page is 64 KiB");
            assert_eq!(body["returned_bytes"], 65_536, "{body}");
            assert_eq!(body["cap_bytes"], 65_536, "{body}");
            assert_eq!(body["next_cursor"], cursor + 65_536, "{body}");
            assert_eq!(body["next"]["tool"], "terminal.read", "{body}");
            assert_eq!(body["next"]["arguments"]["id"], id, "{body}");
            assert_eq!(
                body["next"]["arguments"]["cursor"], body["next_cursor"],
                "{body}"
            );
            saw_cap = true;
        }
        collected.push_str(data);
        cursor = body["cursor"].as_u64().expect("cursor");
        if collected.bytes().filter(|byte| *byte == b'y').count() >= 100_000 {
            break;
        }
    }
    assert!(
        saw_cap,
        "the 100000-byte output is capped on its first page"
    );
    assert!(
        collected.bytes().filter(|byte| *byte == b'y').count() >= 100_000,
        "following the next hints collects the whole output: {} bytes",
        collected.len()
    );

    // An explicit in-ceiling limit is the caller's own page: no default cap and no hints.
    let explicit = client
        .call(
            "terminal.read",
            json!({ "id": id, "cursor": 0, "limit": 100_000 }),
        )
        .await;
    assert_eq!(explicit["result"]["isError"], false, "{explicit}");
    let body = json_of(&explicit);
    assert_eq!(
        body["data"].as_str().expect("data").len(),
        100_000,
        "an explicit limit retrieves more than the default page: {body}"
    );
    assert!(
        body.get("truncated").is_none(),
        "an explicit in-ceiling limit carries no default-cap hints: {body}"
    );
    let closed = client.call("terminal.close", json!({ "id": id })).await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn browser_eval_caps_default_value_and_explicit_max_bytes_retrieves_more() {
    let Some(chrome) = browser::chrome_or_skip() else {
        return;
    };
    let _gate = browser::launch_gate().await;
    let _explicit = browser::ExplicitBrowser::set(&chrome);
    let device = start("mcp-media-eval").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let begun = client
        .call_raw("task.begin", json!({ "title": "Media browser eval" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let opened = client
        .call_raw(
            "browser.open",
            json!({ "url": "data:text/html,<title>MEDIA_EVAL</title>" }),
        )
        .await;
    assert_eq!(opened["result"]["isError"], false, "{opened}");
    let target = json_of(&opened)["target"]
        .as_str()
        .expect("target")
        .to_owned();
    let expression = "\"x\".repeat(200000)";

    let first = client
        .call(
            "browser.eval",
            json!({ "target": target, "expression": expression }),
        )
        .await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let body = json_of(&first);
    assert_eq!(body["type"], "string", "{body}");
    assert_eq!(body["value"].as_str().expect("value").len(), 65_536);
    assert_eq!(body["truncated"], true, "{body}");
    assert_eq!(body["bytes"], 200_000, "{body}");
    assert_eq!(body["cap_bytes"], 65_536, "{body}");
    assert_eq!(body["next"]["tool"], "browser.eval", "{body}");
    assert_eq!(body["next"]["arguments"]["max_bytes"], 1_048_576, "{body}");
    assert_eq!(body["next"]["arguments"]["target"], target, "{body}");
    assert_eq!(
        body["next"]["arguments"]["expression"], expression,
        "{body}"
    );

    let more = client
        .call(
            "browser.eval",
            json!({
                "target": target,
                "expression": expression,
                "max_bytes": 200_000,
            }),
        )
        .await;
    assert_eq!(more["result"]["isError"], false, "{more}");
    let body = json_of(&more);
    assert_eq!(body["type"], "string", "{body}");
    assert_eq!(body["value"].as_str().expect("value").len(), 200_000);
    assert!(
        body.get("truncated").is_none(),
        "the whole value fits the requested page: {body}"
    );
    assert!(body.get("next").is_none(), "{body}");

    let over = client
        .call(
            "browser.eval",
            json!({
                "target": target,
                "expression": expression,
                "max_bytes": 1_048_577,
            }),
        )
        .await;
    assert_eq!(over["error"]["code"], -32602, "{over}");
    let zero = client
        .call(
            "browser.eval",
            json!({
                "target": target,
                "expression": expression,
                "max_bytes": 0,
            }),
        )
        .await;
    assert_eq!(zero["error"]["code"], -32602, "{zero}");
    let closed = client
        .call("browser.close", json!({ "target": target }))
        .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let ended = client
        .call_raw(
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    // The page's task is ended; `browser.shutdown` is a full-profile management call that
    // refuses while an ended task's page record is still settling, so cleanup is best-effort.
    let _ = client.call("browser.shutdown", json!({})).await;
}

/// A page filled with incompressible noise: its PNG screenshot is over a megabyte, above the
/// 512 KiB default cap and under the `full: true` cap of 8 MiB. It is sized to the viewport so
/// the capture dimensions are predictable across headless window decorations.
#[cfg(target_os = "linux")]
fn noisy_canvas_page() -> String {
    let html = r#"<!doctype html><html><head><meta charset="utf-8"><title>MEDIA_SCREENSHOT</title></head>
<body style="margin:0;background:white"><canvas id="c" style="display:block"></canvas>
<script>
const canvas = document.getElementById('c');
canvas.width = innerWidth;
canvas.height = Math.max(0, innerHeight - 100);
const context = canvas.getContext('2d');
const pixels = context.createImageData(canvas.width, canvas.height);
let state = 0x12345678;
for (let i = 0; i < pixels.data.length; i += 4) {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  pixels.data[i] = state & 255;
  pixels.data[i + 1] = (state >>> 8) & 255;
  pixels.data[i + 2] = (state >>> 16) & 255;
  pixels.data[i + 3] = 255;
}
context.putImageData(pixels, 0, 0);
</script></body></html>"#;
    format!("data:text/html;base64,{}", BASE64.encode(html.as_bytes()))
}

/// Real Chrome: a screenshot over the default cap is scaled inside 512 KiB / 1280 px and points
/// at `full: true`; `full` retrieves the original; `format: "json"` is the non-vision fallback.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn browser_screenshot_over_the_default_cap_scales_and_full_retrieves_the_original() {
    let Some(chrome) = browser::chrome_or_skip() else {
        return;
    };
    let _gate = browser::launch_gate().await;
    let _explicit = browser::ExplicitBrowser::set(&chrome);
    let device = start("mcp-media-screenshot").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let begun = client
        .call_raw("task.begin", json!({ "title": "Media noisy screenshot" }))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let opened = client
        .call_raw("browser.open", json!({ "url": noisy_canvas_page() }))
        .await;
    assert_eq!(opened["result"]["isError"], false, "{opened}");
    let target = json_of(&opened)["target"]
        .as_str()
        .expect("target")
        .to_owned();
    // Headless Chrome's viewport is not the whole window (a small amount is decoration), so
    // learn the viewport from the page before predicting the capture's original dimensions.
    let viewport = client
        .call(
            "browser.eval",
            json!({
                "target": target,
                "expression": "innerWidth + 'x' + innerHeight",
            }),
        )
        .await;
    assert_eq!(viewport["result"]["isError"], false, "{viewport}");
    let viewport = json_of(&viewport);
    let viewport = viewport["value"]
        .as_str()
        .expect("a viewport string")
        .split_once('x')
        .map(|(width, height)| {
            (
                width.parse::<u64>().expect("viewport width"),
                height.parse::<u64>().expect("viewport height"),
            )
        })
        .expect("viewport as WIDTHxHEIGHT");
    assert!(
        viewport.0 <= 1280 && viewport.1 >= 400,
        "a desktop-sized viewport: {viewport:?}"
    );
    let original_width = viewport.0;
    let original_height = viewport.1;

    // Default: 1280x800 noise exceeds 512 KiB, so the answer is an image block and a metadata
    // block that names the original, marks the answer scaled/truncated, and offers `full: true`.
    let captured = client
        .call("browser.screenshot", json!({ "target": target }))
        .await;
    assert_eq!(captured["result"]["isError"], false, "{captured}");
    let content = captured["result"]["content"]
        .as_array()
        .expect("the screenshot content is an array");
    assert_eq!(content.len(), 2, "image block plus metadata: {captured}");
    assert_eq!(content[0]["type"], "image", "{captured}");
    assert_eq!(content[0]["mimeType"], "image/png", "{captured}");
    let default_png = BASE64
        .decode(content[0]["data"].as_str().expect("base64 image"))
        .expect("the image block is base64 PNG");
    let metadata: Value = serde_json::from_str(content[1]["text"].as_str().expect("metadata text"))
        .expect("metadata is JSON");
    assert_eq!(metadata["mime"], "image/png", "{metadata}");
    assert_eq!(metadata["full"], false, "{metadata}");
    assert_eq!(
        metadata["scaled"], true,
        "noise exceeds the 512 KiB cap: {metadata}"
    );
    assert_eq!(metadata["truncated"], true, "{metadata}");
    assert!(
        metadata["bytes"].as_u64().expect("bytes") <= 512 * 1024,
        "the default answer is bounded by 512 KiB: {metadata}"
    );
    assert_eq!(
        metadata["bytes"].as_u64().map(|bytes| bytes as usize),
        Some(default_png.len()),
        "bytes is the encoded PNG's length: {metadata}"
    );
    let dimensions = png_dimensions(&default_png);
    assert_eq!(metadata["width"], dimensions.0, "{metadata}");
    assert_eq!(metadata["height"], dimensions.1, "{metadata}");
    assert!(
        dimensions.0 <= 1280 && dimensions.1 <= 1280,
        "the default image is dimension-bounded: {}x{}",
        dimensions.0,
        dimensions.1
    );
    assert_eq!(metadata["original"]["width"], original_width, "{metadata}");
    assert_eq!(
        metadata["original"]["height"], original_height,
        "{metadata}"
    );
    assert!(
        metadata["original"]["bytes"]
            .as_u64()
            .expect("original bytes")
            > 512 * 1024,
        "the original capture is over the default cap: {metadata}"
    );
    assert_eq!(
        metadata["next"],
        json!({
            "tool": "browser.screenshot",
            "arguments": { "target": target, "full": true },
        }),
        "the default answer points at full: true"
    );

    // `full: true` opts into the original capture: under 8 MiB and 4096 px it is not scaled,
    // and it is larger than the default page.
    let full = client
        .call(
            "browser.screenshot",
            json!({ "target": target, "full": true }),
        )
        .await;
    assert_eq!(full["result"]["isError"], false, "{full}");
    let full_content = full["result"]["content"]
        .as_array()
        .expect("the full content is an array");
    assert_eq!(full_content[0]["type"], "image", "{full}");
    let full_png = BASE64
        .decode(full_content[0]["data"].as_str().expect("base64 image"))
        .expect("the full image is base64 PNG");
    let full_metadata: Value =
        serde_json::from_str(full_content[1]["text"].as_str().expect("metadata text"))
            .expect("full metadata is JSON");
    assert_eq!(full_metadata["full"], true, "{full_metadata}");
    assert_eq!(
        full_metadata["scaled"], false,
        "viewport-sized noise fits the 8 MiB / 4096 px full cap: {full_metadata}"
    );
    assert_eq!(full_metadata["truncated"], false, "{full_metadata}");
    assert_eq!(full_metadata["next"], Value::Null, "{full_metadata}");
    assert_eq!(
        png_dimensions(&full_png),
        (original_width as u32, original_height as u32)
    );
    assert_eq!(
        full_metadata["bytes"].as_u64().map(|bytes| bytes as usize),
        Some(full_png.len()),
        "{full_metadata}"
    );
    assert!(
        full_png.len() > default_png.len() && full_png.len() > 512 * 1024,
        "full retrieves the larger capture: full={} default={}",
        full_png.len(),
        default_png.len()
    );

    // `format: "json"` is the non-vision fallback for the same default capture: one text block
    // with the base64 in JSON and a next hint that keeps the fallback format.
    let fallback = client
        .call(
            "browser.screenshot",
            json!({ "target": target, "format": "json" }),
        )
        .await;
    assert_eq!(fallback["result"]["isError"], false, "{fallback}");
    let fallback_content = fallback["result"]["content"]
        .as_array()
        .expect("fallback content");
    assert_eq!(fallback_content.len(), 1, "one text block: {fallback}");
    assert_eq!(fallback_content[0]["type"], "text", "{fallback}");
    let body: Value =
        serde_json::from_str(fallback_content[0]["text"].as_str().expect("JSON text"))
            .expect("the fallback is JSON");
    assert_eq!(body["format"], "png", "{body}");
    assert_eq!(body["mime"], "image/png", "{body}");
    assert_eq!(body["scaled"], true, "{body}");
    assert_eq!(body["truncated"], true, "{body}");
    assert_eq!(
        body["next"],
        json!({
            "tool": "browser.screenshot",
            "arguments": { "target": target, "format": "json", "full": true },
        }),
        "the fallback keeps format json in its next hint"
    );
    assert_eq!(
        BASE64
            .decode(body["data"].as_str().expect("base64 image"))
            .expect("fallback image is base64 PNG"),
        default_png,
        "the fallback carries the same default image bytes as the image block"
    );

    let closed = client
        .call("browser.close", json!({ "target": target }))
        .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
    let ended = client
        .call_raw(
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    // The page's task is ended; `browser.shutdown` is a full-profile management call that
    // refuses while an ended task's page record is still settling, so cleanup is best-effort.
    let _ = client.call("browser.shutdown", json!({})).await;
}

/// On a box with no per-user helper, `screen.capture` is an honest refusal, never a picture.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn screen_capture_refuses_honestly_when_no_helper_is_running() {
    let device = start("mcp-media-screen-absent").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let refused = client.call("screen.capture", json!({})).await;
    assert_eq!(
        refused["result"]["isError"], true,
        "no helper is a refusal, not a picture: {refused}"
    );
    let message = text_of(&refused);
    assert!(
        message.contains("screen.capture: no per-user helper is running on this device"),
        "the refusal names the tool and the missing helper: {message}"
    );
    let content = refused["result"]["content"]
        .as_array()
        .expect("a refusal still carries content");
    assert!(
        content.iter().all(|block| block["type"] != "image"),
        "a refusal never carries an image block: {refused}"
    );
}

/// One raw JSON-RPC request to the local page's `/api/local/mcp` door (same-origin, no token).
async fn panel_call(device: &Device, request: Value) -> Value {
    let base = device.mcp_url.trim_end_matches("/mcp").to_owned();
    let response = reqwest::Client::new()
        .post(format!("{base}/api/local/mcp"))
        .header("content-type", "application/json")
        .header("sec-fetch-site", "same-origin")
        // The fixture boots with `config.port = 0`; the local-origin gate compares against the
        // configured port, so the same-origin Origin is `http://127.0.0.1:0` (real configs carry
        // the real port). Sec-Fetch-Site alone would also pass the no-Origin branch.
        .header("origin", "http://127.0.0.1:0")
        .body(request.to_string())
        .send()
        .await
        .expect("the page door answers");
    let status = response.status();
    let text = response.text().await.expect("the page door answer reads");
    assert_eq!(status, 200, "the page door answers HTTP 200: {text}");
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("the page door answers JSON ({error}): {text}"))
}

/// C1: media shaping is AI-door only. The local page keeps the legacy single text block for
/// captures, gets whole-file `files.read` answers (no 64 KiB page / metadata / truncation), and
/// its shaping-only arguments are not stripped or validated by the media gate.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn panel_door_keeps_legacy_media_answers_while_ai_doors_are_shaped() {
    let device = start("mcp-media-panel").await;
    let big: String = "0123456789abcdef".repeat(6 * 1024); // 96 KiB > the 64 KiB AI page
    fs::write(device.config.files_root.join("big.txt"), &big).expect("the fixture file writes");

    // The local page keeps the legacy transaction contract: a Required call rides a page txn.
    let begun = panel_call(
        &device,
        json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": { "name": "txn.begin", "arguments": { "purpose": "page media regression" } },
        }),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let begun_body: Value = serde_json::from_str(text_of(&begun)).expect("txn.begin answers JSON");
    let txn = begun_body["txn"].as_str().expect("page txn id").to_owned();

    // 1. `files.read` on the page door returns the whole file in one legacy text block.
    let answer = panel_call(
        &device,
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "files.read", "arguments": { "path": "big.txt", "txn": txn } },
        }),
    )
    .await;
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let content = answer["result"]["content"]
        .as_array()
        .expect("the page answer has content blocks");
    assert_eq!(
        content.len(),
        1,
        "the page door gets one legacy text block, never paging metadata: {answer}"
    );
    assert_eq!(content[0]["type"], "text", "{answer}");
    assert_eq!(
        content[0]["text"].as_str().expect("text"),
        big,
        "the whole 96 KiB file is returned, not a 64 KiB page"
    );

    // 2. Shaping-only arguments reach the page's capability parsers unchanged: they are refused
    // as unknown arguments (or ignored), never stripped/validated by the AI media gate.
    for (id, name, arguments) in [
        (
            2,
            "files.read",
            json!({ "path": "big.txt", "max_bytes": 0, "txn": txn }),
        ),
        (
            3,
            "files.read",
            json!({ "path": "big.txt", "cursor": 0, "txn": txn }),
        ),
        (
            4,
            "browser.screenshot",
            json!({ "target": "missing-target", "format": "json", "txn": txn }),
        ),
        (
            5,
            "browser.screenshot",
            json!({ "target": "missing-target", "full": true, "txn": txn }),
        ),
    ] {
        let answer = panel_call(
            &device,
            json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": name, "arguments": arguments },
            }),
        )
        .await;
        // The legacy capability parser answers a JSON-RPC -32602 argument error (the old raw
        // contract), never the media gate's tool-level refusal or stripped argument.
        let message = answer["error"]["message"].as_str().unwrap_or("");
        assert!(
            message.contains("not what this tool takes"),
            "{name}: the legacy capability parser refuses the unknown argument: {answer}"
        );
        assert!(
            !message.contains("/mcp/all")
                && !message.contains("at least 1")
                && !message.contains("at least 4"),
            "{name}: the AI media gate did not run for the page door: {message}"
        );
    }

    // 3. `screen.capture` on a helper-less box is the legacy single-text refusal, never an image.
    let refused = panel_call(
        &device,
        json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/call",
            "params": { "name": "screen.capture", "arguments": {} },
        }),
    )
    .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let content = refused["result"]["content"]
        .as_array()
        .expect("the refusal has content blocks");
    assert_eq!(
        content.len(),
        1,
        "legacy refusal is one text block: {refused}"
    );
    assert_eq!(content[0]["type"], "text", "{refused}");
    assert!(
        content[0]["text"]
            .as_str()
            .is_some_and(|text| text
                .contains("screen.capture: no per-user helper is running on this device")),
        "{refused}"
    );

    // 4. Real Chrome: the page's screenshot is the legacy JSON text block (no image block).
    if let Some(chrome) = browser::chrome_or_skip() {
        let _gate = browser::launch_gate().await;
        let _explicit = browser::ExplicitBrowser::set(&chrome);
        let opened = panel_call(
            &device,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {
                    "name": "browser.open",
                    "arguments": { "url": "data:text/html,<title>PANEL_SCREENSHOT</title>", "txn": txn },
                },
            }),
        )
        .await;
        assert_eq!(opened["result"]["isError"], false, "{opened}");
        let opened_body: Value =
            serde_json::from_str(text_of(&opened)).expect("browser.open answers JSON");
        let target = opened_body["target"]
            .as_str()
            .expect("opened target")
            .to_owned();
        let shot = panel_call(
            &device,
            json!({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": {
                    "name": "browser.screenshot",
                    "arguments": { "target": target, "txn": txn },
                },
            }),
        )
        .await;
        assert_eq!(shot["result"]["isError"], false, "{shot}");
        let content = shot["result"]["content"]
            .as_array()
            .expect("the page screenshot has content blocks");
        assert_eq!(
            content.len(),
            1,
            "the page door gets one legacy JSON block: {shot}"
        );
        assert_eq!(
            content[0]["type"], "text",
            "never an image block on the page door: {shot}"
        );
        let body: Value =
            serde_json::from_str(content[0]["text"].as_str().expect("legacy JSON text"))
                .expect("the legacy screenshot text is parseable JSON");
        assert_eq!(body["format"], "png", "{body}");
        assert!(
            body["data"]
                .as_str()
                .is_some_and(|data| data.starts_with("iVBORw0KGgo")),
            "the legacy answer carries base64 PNG in JSON: {body}"
        );
        let closed = panel_call(
            &device,
            json!({
                "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                "params": { "name": "browser.close", "arguments": { "target": target, "txn": txn } },
            }),
        )
        .await;
        assert_eq!(closed["result"]["isError"], false, "{closed}");
    }
}

/// H2: the internal legacy tools are unreachable from an AI door; the refusal happens before
/// any task, transaction or audit side effect.
#[tokio::test]
async fn ai_door_refuses_internal_legacy_tools_without_creating_a_task() {
    let device = start("mcp-media-ai-internal").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    for (name, arguments) in [
        (
            "txn.begin",
            json!({ "purpose": "ai must not open transactions" }),
        ),
        (
            "txn.commit",
            json!({ "txn": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }),
        ),
        (
            "txn.abort",
            json!({ "txn": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }),
        ),
        ("browser.cast", json!({ "target": "missing" })),
    ] {
        let refused = client.call_raw(name, arguments).await;
        let message = refused["error"]["message"].as_str().unwrap_or("");
        assert!(
            message.contains("not available to AI clients"),
            "{name}: the AI door refuses an internal tool: {refused}"
        );
        assert!(
            message.contains(name),
            "{name}: the refusal names the tool: {refused}"
        );
        assert!(
            refused.get("result").is_none(),
            "{name}: no tool result (and no side effect) was produced: {refused}"
        );
    }
    let listed = client.call("task.list", json!({})).await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    let body: Value = serde_json::from_str(text_of(&listed)).expect("task.list JSON");
    assert_eq!(
        body["tasks"],
        json!([]),
        "a refused internal call creates no auto task: {body}"
    );
}

/// M4: a file larger than 1 MiB is refused (the page cap is 1 MiB, not a window into a larger
/// file); `cursor` does not turn the refusal into a page.
#[tokio::test]
async fn files_read_refuses_a_file_over_one_mib_instead_of_paging_it() {
    let device = start("mcp-media-files-too-big").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let path = device.config.files_root.join("too-big.txt");
    fs::write(&path, "x".repeat(1_048_577)).expect("the oversized fixture writes");
    for arguments in [
        json!({ "path": "too-big.txt" }),
        json!({ "path": "too-big.txt", "cursor": 65_536 }),
        json!({ "path": "too-big.txt", "cursor": 1_048_576 }),
    ] {
        let refused = client.call("files.read", arguments).await;
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let message = text_of(&refused);
        assert!(
            message.contains("the file is 1048577 bytes") && message.contains("the cap is 1048576"),
            "a >1 MiB file is refused with the read cap, not paged: {message}"
        );
    }
}

/// M2: a real terminal's default 64 KiB page keeps multi-byte characters whole, and the text and
/// base64 views agree on every page.
#[cfg(unix)]
#[tokio::test]
async fn terminal_read_default_page_keeps_multibyte_characters_whole() {
    let device = start("mcp-media-terminal-utf8").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let created = client
        .call(
            "terminal.create",
            json!({ "kind": "pty", "shell": "/bin/sh", "rows": 24, "cols": 80 }),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let id = json_of(&created)["id"].as_str().expect("id").to_owned();
    let written = client
        .call(
            "terminal.write",
            json!({ "id": id, "data": "printf '€%.0s' $(seq 1 30000)\n" }),
        )
        .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut collected = String::new();
    let mut cursor = 0u64;
    let mut pages = 0usize;
    let mut saw_truncated = false;
    while Instant::now() < deadline {
        let read = client
            .call(
                "terminal.read",
                json!({ "id": id, "cursor": cursor, "wait_ms": 100 }),
            )
            .await;
        assert_eq!(read["result"]["isError"], false, "{read}");
        let body = json_of(&read);
        let data = body["data"].as_str().expect("data");
        let decoded = BASE64
            .decode(body["data_base64"].as_str().expect("data_base64"))
            .expect("data_base64 decodes");
        assert_eq!(
            decoded,
            data.as_bytes(),
            "text and base64 carry the same bytes on page {pages}: {body}"
        );
        assert!(
            !data.contains('\u{FFFD}'),
            "no multi-byte character was split at a page boundary: {:?}",
            &data[data.len().saturating_sub(12)..]
        );
        if body.get("truncated").is_some() {
            saw_truncated = true;
            assert_eq!(body["truncated"], true, "{body}");
            let returned = body["returned_bytes"].as_u64().expect("returned_bytes");
            assert_eq!(returned, decoded.len() as u64, "{body}");
            assert_eq!(body["next_cursor"], cursor + returned, "{body}");
        }
        collected.push_str(data);
        cursor = body["cursor"].as_u64().expect("cursor");
        pages += 1;
        if collected.matches('€').count() >= 30_000 {
            break;
        }
        if body["alive"] == false {
            break;
        }
    }
    assert!(
        saw_truncated,
        "the 90,000-byte output exceeded one default page"
    );
    assert!(
        collected.matches('€').count() >= 30_000,
        "all 30,000 euro signs were collected across {pages} pages: {} bytes",
        collected.len()
    );
}
