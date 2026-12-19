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
    let mut arguments = arguments
        .as_object()
        .unwrap_or_else(|| panic!("arguments are an object: {arguments}"))
        .clone();
    let shaping = match crate::mcp::media::take_shaping(tool, &mut arguments) {
        Ok(shaping) => shaping,
        Err(_) => panic!("{tool} accepts the shaping arguments"),
    };
    let answer = match crate::mcp::media::shape(tool, shaping, Ok(raw.to_string())) {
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
    assert_eq!(body["next"]["tool"], "runs.exec", "{body}");
    assert_eq!(
        body["next"]["arguments"]["max_output_bytes"], 1_048_576,
        "{body}"
    );
    assert_eq!(body["next"]["arguments"]["command"], command, "{body}");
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
    assert_eq!(structured["next"]["tool"], "runs.exec", "{failed}");
    assert_eq!(
        structured["next"]["arguments"]["max_output_bytes"], 1_048_576,
        "{failed}"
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
    if browser::chrome_or_skip().is_none() {
        return;
    }
    let _gate = browser::launch_gate().await;
    let device = start("mcp-media-eval").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let created = client
        .call(
            "terminal.create",
            json!({ "kind": "pty", "shell": "/bin/cat" }),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let session = json_of(&created)["id"]
        .as_str()
        .expect("session")
        .to_owned();
    let begun = client
        .call_raw(
            "txn.begin",
            json!({ "session": session, "purpose": "own a browser tab" }),
        )
        .await;
    let txn = txn_id_of(&begun);
    let opened = client
        .call_raw(
            "browser.open",
            json!({ "url": "data:text/html,<title>MEDIA_EVAL</title>", "txn": txn }),
        )
        .await;
    assert_eq!(opened["result"]["isError"], false, "{opened}");
    let target = json_of(&opened)["target"]
        .as_str()
        .expect("target")
        .to_owned();
    let expression = "\"x\".repeat(200000)";

    let first = client
        .call_raw(
            "browser.eval",
            json!({ "target": target, "expression": expression, "txn": txn }),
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
        .call_raw(
            "browser.eval",
            json!({
                "target": target,
                "expression": expression,
                "max_bytes": 200_000,
                "txn": txn,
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
        .call_raw(
            "browser.eval",
            json!({
                "target": target,
                "expression": expression,
                "max_bytes": 1_048_577,
                "txn": txn,
            }),
        )
        .await;
    assert_eq!(over["error"]["code"], -32602, "{over}");
    let zero = client
        .call_raw(
            "browser.eval",
            json!({
                "target": target,
                "expression": expression,
                "max_bytes": 0,
                "txn": txn,
            }),
        )
        .await;
    assert_eq!(zero["error"]["code"], -32602, "{zero}");
    let closed = client
        .call_raw("browser.close", json!({ "target": target, "txn": txn }))
        .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");
}
