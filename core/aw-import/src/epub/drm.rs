// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 识别 DRM 加密的 EPUB。目录通常是明文、正文是密文，不拦下来就会建出一本乱码书。

use quick_xml::events::Event;

use super::xml::{local_name, reader};

/// 只是字体混淆（IDPF / Adobe），正文没有加密。
const FONT_OBFUSCATION: [&str; 2] = [
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];

/// 存在就说明是商店 DRM（Adobe ADEPT 的 rights.xml、Apple FairPlay 的 sinf.xml）。
pub const DRM_MARKERS: [&str; 2] = ["META-INF/rights.xml", "META-INF/sinf.xml"];

pub const ENCRYPTION_XML: &str = "META-INF/encryption.xml";

/// encryption.xml 里有没有字体混淆以外的加密条目。
/// 每个 `EncryptedData` 都要有字体混淆算法才算没加密；没写算法的也当加密。
pub fn encryption_is_drm(src: &str) -> bool {
    let mut r = reader(src);
    let mut in_data = false;
    let mut data_has_font_alg = false;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local_name(&e).as_str() {
                "encrypteddata" => {
                    in_data = true;
                    data_has_font_alg = false;
                }
                "encryptionmethod" if in_data => {
                    let alg = super::xml::attr(&e, "algorithm").unwrap_or_default();
                    if !FONT_OBFUSCATION.contains(&alg.trim()) {
                        return true;
                    }
                    data_has_font_alg = true;
                }
                _ => {}
            },
            Ok(Event::End(e)) => {
                let name = e.local_name().as_ref().to_ascii_lowercase();
                if name == "encrypteddata" {
                    if !data_has_font_alg {
                        return true;
                    }
                    in_data = false;
                }
            }
            Ok(Event::Eof) => return false,
            // encryption.xml 本身坏了：宁可当成加密，也不要建出乱码书
            Err(_) => return true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(inner: &str) -> String {
        format!(r#"<encryption xmlns:enc="http://www.w3.org/2001/04/xmlenc#">{inner}</encryption>"#)
    }

    #[test]
    fn empty_encryption_is_not_drm() {
        assert!(!encryption_is_drm(&doc("")));
    }

    #[test]
    fn missing_algorithm_is_drm() {
        assert!(encryption_is_drm(&doc(
            "<enc:EncryptedData></enc:EncryptedData>"
        )));
    }

    #[test]
    fn mixed_font_and_aes_is_drm() {
        let inner = r#"<enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/></enc:EncryptedData><enc:EncryptedData><enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes128-cbc"/></enc:EncryptedData>"#;
        assert!(encryption_is_drm(&doc(inner)));
    }
}
