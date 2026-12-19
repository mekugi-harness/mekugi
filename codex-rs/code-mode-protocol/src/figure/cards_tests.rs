use super::*;
use crate::figure::validate_figure_json;
use pretty_assertions::assert_eq;
use serde_json::json;

fn encode(format: ImageFormat, width: u32) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, 512)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

fn card(mime: &str, bytes: &[u8]) -> Value {
    json!({"title":"Recorder","thumbnail":{"data":format!("data:image/{mime};base64,{}",STANDARD.encode(bytes)),"alt":"Preview"}})
}

fn admit(items: Vec<Value>) -> Result<Value, String> {
    let raw = json!({"type":"cards","title":"Tools","items":items});
    validate_figure_json(&raw.to_string()).map(|s| serde_json::from_str(&s).unwrap())
}

#[test]
fn static_images_round_trip() {
    for (mime, format) in [
        ("png", ImageFormat::Png),
        ("jpeg", ImageFormat::Jpeg),
        ("webp", ImageFormat::WebP),
    ] {
        let bytes = encode(format, 512);
        let item = card(mime, &bytes);
        assert_eq!(admit(vec![item.clone()]).unwrap()["items"][0], item);
        for invalid in [
            &bytes[..bytes.len() - 1],
            &[bytes.as_slice(), &[0]].concat(),
            &bytes.repeat(2),
            &encode(format, 513),
        ] {
            assert!(admit(vec![card(mime, invalid)]).is_err());
        }
    }
}

#[test]
fn reject_unsafe_or_noncanonical_images() {
    let png = encode(ImageFormat::Png, 1);
    let item = card("png", &png);
    assert!(admit(vec![item.clone(); 4]).is_ok());
    assert!(admit(vec![item.clone(); 5]).is_err());
    for alt in ["", "  ", &"字".repeat(201)] {
        let mut bad = item.clone();
        bad["thumbnail"]["alt"] = alt.into();
        assert!(admit(vec![bad]).is_err());
    }
    let uri = item["thumbnail"]["data"].as_str().unwrap();
    for data in [
        uri.to_uppercase(),
        uri.replace("png", "jpeg"),
        uri.replace("png", "gif"),
        uri.replace("png", "svg+xml"),
        format!("{uri} "),
        uri.replace(',', ",-_"),
        "https://example.org/".into(),
    ] {
        let mut bad = item.clone();
        bad["thumbnail"]["data"] = data.into();
        assert!(admit(vec![bad]).is_err());
    }
    // Two complete frames, red then blue. Both have valid container lengths.
    for (mime, encoded) in [
        (
            "png",
            "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAACGFjVEwAAAACAAAAAPONk3AAAAAaZmNUTAAAAAAAAAACAAAAAgAAAAAAAAAAAAEACgAA6FTcAAAAABZJREFUeJxj/M/AwMDAwMTAwMDAwAAADR0BA2rCm+kAAAAaZmNUTAAAAAEAAAACAAAAAgAAAAAAAAAAAAEACgAAcyc21AAAABpmZEFUAAAAAnicY2Rg+M/AwMDEwMDAwMAAAAsfAQM5oA0PAAAAAElFTkSuQmCC",
        ),
        (
            "webp",
            "UklGRsQAAABXRUJQVlA4WAoAAAACAAAAAQAAAQAAQU5JTQYAAAAAAAAAAABBTk1GSgAAAAAAAAAAAAEAAAEAAGQAAAJWUDggMgAAADABAJ0BKgIAAgABQCYloAADcAD+8ut///mwP/bz/wR6Af//0uD//pcH//S4P/SkAAAAQU5NRkYAAAAAAAAAAAABAAABAABkAAAAVlA4IC4AAAA0AQCdASoCAAIAAAAmJaAAA3AA/vtV4///S4P/+lwf/9Lg/9Lg//rV5Vesq6AA",
        ),
    ] {
        let bytes = STANDARD.decode(encoded).unwrap();
        assert!(admit(vec![card(mime, &bytes)]).is_err());
    }
    for tag in [b"acTL", b"fcTL", b"fdAT"] {
        let mut animated = png.clone();
        animated[37..41].copy_from_slice(tag);
        assert!(admit(vec![card("png", &animated)]).is_err());
    }
    for tag in [b"ANIM", b"ANMF", b"VP8X"] {
        let mut animated = encode(ImageFormat::WebP, 1);
        animated[12..16].copy_from_slice(tag);
        animated[20] |= 2;
        assert!(admit(vec![card("webp", &animated)]).is_err());
    }
}

#[test]
fn compressed_budgets() {
    let mut bytes = encode(ImageFormat::Jpeg, 1);
    let length = 12288 - bytes.len() - 2;
    let mut comment = vec![0xff, 0xfe];
    comment.extend_from_slice(&(length as u16).to_be_bytes());
    comment.resize(length + 2, 0);
    bytes.splice(2..2, comment);
    let item = card("jpeg", &bytes);
    assert!(admit(vec![item.clone(); 3]).is_ok());
    let mut over = vec![item; 3];
    over.push(card("png", &encode(ImageFormat::Png, 1)));
    let grouped = |items: &[Value]| {
        let blocks: Vec<_> = items
            .chunks(2)
            .map(|group| json!({"type":"cards","title":"Tools","items":group}))
            .collect();
        validate_figure_json(
            &json!({"type":"report","title":"Recorders","blocks":blocks}).to_string(),
        )
    };
    assert!(grouped(&over[..3]).is_ok());
    assert!(grouped(&over).unwrap_err().contains("36864"));
    assert!(
        grouped(&vec![over[3].clone(); 5])
            .unwrap_err()
            .contains("4 thumbnails")
    );
    assert!(admit(over).unwrap_err().contains("36864"));
    bytes.splice(2..2, [0xff, 0xfe, 0, 2]);
    assert!(admit(vec![card("jpeg", &bytes)]).is_err());
}

#[test]
fn limits_and_links() {
    let link = json!({"label":" Docs ","url":"https://EXAMPLE.org"});
    let item = json!({"title":"Recorder","links":vec![link.clone();4]});
    assert_eq!(
        admit(vec![item.clone(); 16]).unwrap()["items"][0]["links"],
        json!([{"label":"Docs","url":"https://example.org/"}])
    );
    assert!(admit(vec![item; 17]).is_err());
    for (key, entries) in [
        ("links", vec![link; 5]),
        ("facts", vec![json!({"label":"OS","value":"Linux"}); 9]),
        ("metadata", vec![json!("OS"); 7]),
    ] {
        assert!(admit(vec![json!({"title":"A",key:entries})]).is_err());
    }
    assert!(
        admit(vec![
            json!({"title":"A","links":[{"label":"Docs","url":"http://example.org"}]})
        ])
        .is_err()
    );
}
