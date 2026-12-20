use super::Family;
use super::INVALID;
use super::common;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::ImageFormat;
use image::ImageReader;
use image::Limits;
use serde_json::Value;
use std::io::Cursor;

pub(super) const FAMILY: Family = Family {
    types: &["cards"],
    pages: &[(
        "cards",
        r#"cards Products and comparisons
Required title, items of {title}
Optional layout auto|list|compare|profile, note, sources, unit, version. Item strings headline, badge, description; metadata strings, facts {label,value} strings, links {label,url} HTTPS, thumbnail {data,alt}
Limits 1-16 items, 3 columns, 8 facts, 6 metadata, 4 links per item. Up to 4 static data:image/png;base64,... (also jpeg, webp), 512x512, 12 KiB each, 36 KiB total, alt required <=200 chars
figure({"type":"cards","title":"Recorders","items":[{"title":"Field","headline":"Free","metadata":["Linux"],"facts":[{"label":"Export","value":"WAV"}]}]})"#,
    )],
    normalize: Some(normalize),
};

fn fields(value: &Value, allowed: &[&str]) -> Result<(), String> {
    if !value
        .as_object()
        .is_some_and(|o| o.keys().all(|key| allowed.contains(&key.as_str())))
    {
        return Err(INVALID.into());
    }
    Ok(())
}

fn string<'a>(value: &'a Value, field: &str, max: usize) -> Result<&'a str, String> {
    let s = value.as_str().ok_or(INVALID)?;
    common::check_text(field, s, max, true)?;
    Ok(s)
}

fn entries<'a>(item: &'a Value, key: &str, max: usize) -> Result<&'a [Value], String> {
    let Some(value) = item.get(key) else {
        return Ok(&[]);
    };
    let list = value.as_array().ok_or(INVALID)?;
    if list.len() > max {
        return Err(format!("figure.{key} exceeds {max} entries"));
    }
    Ok(list)
}

#[derive(Default)]
pub(super) struct ThumbnailBudget {
    count: usize,
    bytes: usize,
}

fn normalize(data: Value) -> Result<Value, String> {
    normalize_with_budget(data, &mut ThumbnailBudget::default())
}

pub(super) fn normalize_with_budget(
    mut data: Value,
    budget: &mut ThumbnailBudget,
) -> Result<Value, String> {
    fields(
        &data,
        &[
            "type", "version", "title", "unit", "note", "layout", "items",
        ],
    )?;
    string(&data["title"], "title", common::MAX_TITLE_CHARS)?;
    for key in ["unit", "note"] {
        if data.get(key).is_some_and(|v| !v.is_string()) {
            return Err(INVALID.into());
        }
    }
    if let Some(layout) = data.get("layout")
        && !matches!(
            layout.as_str(),
            Some("auto" | "list" | "profile" | "compare")
        )
    {
        return Err(INVALID.into());
    }
    let items = data["items"].as_array_mut().ok_or(INVALID)?;
    if !(1..=16).contains(&items.len()) {
        return Err("figure.items requires 1-16 cards".into());
    }
    for item in items {
        fields(
            item,
            &[
                "title",
                "headline",
                "badge",
                "description",
                "metadata",
                "facts",
                "links",
                "thumbnail",
            ],
        )?;
        string(&item["title"], "title", common::MAX_TITLE_CHARS)?;
        for (key, max) in [
            ("headline", common::MAX_DISPLAY_CHARS),
            ("badge", common::MAX_LABEL_CHARS),
            ("description", common::MAX_DESCRIPTION_CHARS),
        ] {
            if let Some(value) = item.get(key) {
                string(value, key, max)?;
            }
        }
        for entry in entries(item, "metadata", 6)? {
            string(entry, "metadata", common::MAX_DETAIL_CHARS)?;
        }
        for fact in entries(item, "facts", 8)? {
            fields(fact, &["label", "value"])?;
            string(&fact["label"], "label", common::MAX_LABEL_CHARS)?;
            string(&fact["value"], "value", common::MAX_DESCRIPTION_CHARS)?;
        }
        if let Some(links) = item.get_mut("links") {
            if links.as_array().is_some_and(|l| l.len() > 4) {
                return Err("figure.links exceeds 4 links".into());
            }
            *links = common::sources(links.take())?;
        }
        if let Some(image) = item.get("thumbnail") {
            fields(image, &["data", "alt"])?;
            string(&image["alt"], "alt", common::MAX_DETAIL_CHARS)?;
            budget.count += 1;
            if budget.count > 4 {
                return Err("figure exceeds 4 thumbnails".into());
            }
            budget.bytes +=
                raster(image["data"].as_str().ok_or(INVALID)?).ok_or("Invalid static thumbnail")?;
            if budget.bytes > 36864 {
                return Err("figure thumbnails exceed 36864 bytes".into());
            }
        }
    }
    Ok(data)
}

fn raster(uri: &str) -> Option<usize> {
    let (prefix, data) = uri.split_once(',')?;
    let format = match prefix {
        "data:image/png;base64" => ImageFormat::Png,
        "data:image/jpeg;base64" => ImageFormat::Jpeg,
        "data:image/webp;base64" => ImageFormat::WebP,
        _ => return None,
    };
    if data.len() > 16384 {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    if bytes.len() > 12288
        || STANDARD.encode(&bytes) != data
        || image::guess_format(&bytes).ok()? != format
    {
        return None;
    }
    match format {
        ImageFormat::Png => png(&bytes[8..])?,
        ImageFormat::Jpeg => jpeg(&bytes[2..])?,
        ImageFormat::WebP => webp(&bytes)?,
        _ => return None,
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(8 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    (decoded.width() > 0 && decoded.height() > 0).then_some(bytes.len())
}

fn png(mut rest: &[u8]) -> Option<()> {
    loop {
        let len = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let chunk = rest.get(4..len.checked_add(8)?)?;
        rest = rest.get(chunk.len() + 4..)?;
        // Decoders can stop at the last scanline without checking the final CRC.
        let mut crc = u32::MAX;
        for byte in chunk {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb88320 } else { 0 };
            }
        }
        if rest.get(..4)? != (!crc).to_be_bytes() {
            return None;
        }
        rest = &rest[4..];
        match &chunk[..4] {
            b"acTL" | b"fcTL" | b"fdAT" => return None,
            b"IEND" => return (len == 0 && rest.is_empty()).then_some(()),
            _ => {}
        }
    }
}

fn webp(bytes: &[u8]) -> Option<()> {
    let size = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
    if size != bytes.len() - 8 {
        return None;
    }
    let mut rest = bytes.get(12..)?;
    let mut frames = 0;
    while !rest.is_empty() {
        let len = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
        let payload = rest.get(8..)?;
        let chunk = payload.get(..len)?;
        match &rest[..4] {
            b"ANIM" | b"ANMF" => return None,
            b"VP8X" if len != 10 || chunk[0] & 2 != 0 => return None,
            b"VP8 " | b"VP8L" => frames += 1,
            _ => {}
        }
        rest = payload.get(len + len % 2..)?;
    }
    (frames == 1).then_some(())
}

// Walk marker lengths so embedded EXIF previews and stuffed scan bytes do
// not count as frames. Progressive scans share one frame header.
fn jpeg(mut rest: &[u8]) -> Option<()> {
    let mut frames = 0;
    let mut scan = false;
    loop {
        if scan {
            rest = rest.get(rest.iter().position(|b| *b == 0xff)?..)?;
        }
        rest = rest.strip_prefix(&[0xff])?;
        while rest.first() == Some(&0xff) {
            rest = &rest[1..];
        }
        let (&marker, tail) = rest.split_first()?;
        rest = tail;
        match marker {
            0x00 | 0xd0..=0xd7 if scan => continue,
            0x00 | 0xd0..=0xd8 => return None,
            0xd9 => return (frames == 1 && rest.is_empty()).then_some(()),
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => frames += 1,
            _ => {}
        }
        scan = marker == 0xda;
        let length = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
        if length < 2 {
            return None;
        }
        rest = rest.get(length..)?;
    }
}

#[cfg(test)]
#[path = "cards_tests.rs"]
mod tests;
