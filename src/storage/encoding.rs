// Runepad | Module: encoding | Depends on: encoding_rs

use encoding_rs::{
    BIG5, EUC_KR, Encoding, GB18030, GBK, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252,
};

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
pub const ENCODINGS: &[&str] = &[
    "UTF-8",
    "UTF-8-BOM",
    "UTF-16 LE",
    "UTF-16 BE",
    "GB18030",
    "GBK",
    "Big5",
    "Shift_JIS",
    "EUC-KR",
    "Windows-1252",
];

/// An explicit decode must never swallow a different encoding's BOM, or
/// silently turn a BOM-less file into one with a signature on the next save.
pub fn decode_as(bytes: &[u8], label: &str) -> Result<(String, String), String> {
    // Older drafts can carry the compact spellings accepted by the writer.
    let label = match label {
        "UTF-16LE" => "UTF-16 LE",
        "UTF-16BE" => "UTF-16 BE",
        _ => label,
    };
    if let Some((enc, _)) = Encoding::for_bom(bytes) {
        let bom = bom_encoding_label(enc);
        if label == bom || (label == "UTF-8" && enc == UTF_8) {
            return decode_file_content(bytes);
        }
        return Err(format!(
            "File has a {bom} signature, incompatible with {label}."
        ));
    }
    let (encoding, label) = match label {
        "UTF-16 LE" | "UTF-16 LE (no BOM)" => (UTF_16LE, "UTF-16 LE (no BOM)"),
        "UTF-16 BE" | "UTF-16 BE (no BOM)" => (UTF_16BE, "UTF-16 BE (no BOM)"),
        "UTF-8-BOM" => (UTF_8, "UTF-8"),
        other => (encoding_from_label(other)?, other),
    };
    let (text, errors) = encoding.decode_without_bom_handling(bytes);
    if errors {
        return Err(format!("Invalid {label} data."));
    }
    Ok((text.into_owned(), label.into()))
}

/// Decode file bytes to Unicode text and return a user-facing encoding label.
pub fn decode_file_content(bytes: &[u8]) -> Result<(String, String), String> {
    if bytes.is_empty() {
        return Ok((String::new(), "UTF-8".to_string()));
    }

    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        // Strip exactly one BOM. A second U+FEFF is part of the document.
        let (decoded, had_errors) = encoding.decode_without_bom_handling(&bytes[bom_len..]);
        if had_errors {
            return Err(
                "Failed to decode file: data is invalid for the detected BOM encoding.".to_string(),
            );
        }
        return Ok((decoded.into_owned(), bom_encoding_label(encoding)));
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok((text.to_string(), "UTF-8".to_string()));
    }

    for (encoding, label) in DETECTION_CANDIDATES {
        let (decoded, _, had_errors) = encoding.decode(bytes);
        if !had_errors {
            return Ok((decoded.into_owned(), label.to_string()));
        }
    }

    Err(
        "Could not detect file encoding. Try saving as UTF-8 or specify a supported encoding."
            .to_string(),
    )
}

/// Encode Unicode text for writing using the tab's encoding label.
pub fn encode_file_content(content: &str, encoding: &str) -> Result<Vec<u8>, String> {
    match encoding {
        "UTF-8" => Ok(content.as_bytes().to_vec()),
        "UTF-8-BOM" => {
            let mut out = Vec::with_capacity(UTF8_BOM.len() + content.len());
            out.extend_from_slice(UTF8_BOM);
            out.extend_from_slice(content.as_bytes());
            Ok(out)
        }
        // encoding_rs maps UTF-16 output to UTF-8. Write code units directly.
        "UTF-16 LE" | "UTF-16LE" | "UTF-16 BE" | "UTF-16BE" | "UTF-16 LE (no BOM)"
        | "UTF-16 BE (no BOM)" => {
            let order = if encoding.contains("LE") {
                u16::to_le_bytes
            } else {
                u16::to_be_bytes
            };
            Ok((!encoding.ends_with("(no BOM)"))
                .then_some(0xfeff)
                .into_iter()
                .chain(content.encode_utf16())
                .flat_map(order)
                .collect())
        }
        label => {
            let enc = encoding_from_label(label)?;
            encode_with(enc, content)
        }
    }
}

fn encode_with(encoding: &'static Encoding, content: &str) -> Result<Vec<u8>, String> {
    let (encoded, _, had_errors) = encoding.encode(content);
    // Some mappings are not bijective (e.g. Shift_JIS yen and backslash).
    if had_errors || encoding.decode_without_bom_handling(&encoded).0 != content {
        return Err(format!(
            "Failed to encode file as {}: character cannot be represented.",
            encoding.name()
        ));
    }
    Ok(encoded.into_owned())
}

fn bom_encoding_label(encoding: &'static Encoding) -> String {
    if encoding == UTF_8 {
        "UTF-8-BOM".to_string()
    } else if encoding == UTF_16LE {
        "UTF-16 LE".to_string()
    } else if encoding == UTF_16BE {
        "UTF-16 BE".to_string()
    } else {
        encoding.name().to_string()
    }
}

const DETECTION_CANDIDATES: &[(&Encoding, &str)] = &[
    (GB18030, "GB18030"),
    (GBK, "GBK"),
    (BIG5, "Big5"),
    (SHIFT_JIS, "Shift_JIS"),
    (EUC_KR, "EUC-KR"),
    (WINDOWS_1252, "Windows-1252"),
];

fn encoding_from_label(label: &str) -> Result<&'static Encoding, String> {
    match label {
        "UTF-8" | "UTF-8-BOM" => Ok(UTF_8),
        "GBK" => Ok(GBK),
        "GB18030" => Ok(GB18030),
        "Big5" => Ok(BIG5),
        "Shift_JIS" => Ok(SHIFT_JIS),
        "EUC-KR" => Ok(EUC_KR),
        "Windows-1252" => Ok(WINDOWS_1252),
        other => Err(format!("Unsupported encoding: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8() {
        let (text, enc) = decode_file_content(b"hello").expect("decode");
        assert_eq!(text, "hello");
        assert_eq!(enc, "UTF-8");
    }

    #[test]
    fn decodes_utf8_bom() {
        let (text, enc) = decode_file_content(b"\xef\xbb\xbfhi").expect("decode");
        assert_eq!(text, "hi");
        assert_eq!(enc, "UTF-8-BOM");
    }

    #[test]
    fn roundtrip_gbk() {
        let original = "中文测试";
        let (encoded, _, _) = GBK.encode(original);
        let bytes = encoded.into_owned();
        let (decoded, enc) = decode_file_content(&bytes).expect("decode");
        assert_eq!(decoded, original);
        assert!(enc == "GBK" || enc == "GB18030");
    }

    #[test]
    fn encodes_gbk_on_write() {
        let bytes = encode_file_content("中文", "GBK").expect("encode");
        let (decoded, enc) = decode_file_content(&bytes).expect("decode");
        assert_eq!(decoded, "中文");
        assert!(enc == "GBK" || enc == "GB18030");
    }

    #[test]
    fn preserves_bom_byte_order_and_surrogate_pairs() {
        for (encoding, bytes) in [
            ("UTF-16 LE", b"\xff\xfe\x2d\x4e\x3d\xd8\x00\xde"),
            ("UTF-16 BE", b"\xfe\xff\x4e\x2d\xd8\x3d\xde\x00"),
        ] {
            let (text, label) = decode_file_content(bytes).expect("decode");
            assert_eq!((text.as_str(), label.as_str()), ("中😀", encoding));
            assert_eq!(encode_file_content(&text, &label).expect("encode"), bytes);
        }
        for encoding in ["UTF-8-BOM", "UTF-16 LE", "UTF-16 BE"] {
            for text in ["", "\u{feff}a", "中文\r\n😀"] {
                let bytes = encode_file_content(text, encoding).expect("encode");
                let (body, label) = decode_file_content(&bytes).expect("decode");
                assert_eq!(label, encoding);
                assert_eq!(body, text);
            }
        }
    }

    #[test]
    fn rejects_malformed_utf16_and_lossy_legacy_encodings() {
        assert!(decode_file_content(b"\xff\xfe\x00").is_err());
        assert!(decode_file_content(b"\xfe\xff\xd8\x00").is_err());
        assert!(encode_file_content("😀", "GBK").is_err());
        assert!(encode_file_content("中", "Windows-1252").is_err());
        assert!(encode_file_content("¥", "Shift_JIS").is_err());
    }
}
