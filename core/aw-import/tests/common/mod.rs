// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 测试辅助：用 zip 现场拼 EPUB 2 / EPUB 3。

#![allow(dead_code)]

use std::io::Write;
use std::path::Path;

use zip::write::SimpleFileOptions;

pub mod mobi;

/// 目录项：标题、指向（`文件#锚点`）、子项。
#[derive(Clone)]
pub struct Toc {
    pub title: String,
    pub href: Option<String>,
    pub children: Vec<Toc>,
}

pub fn toc(title: &str, href: Option<&str>, children: Vec<Toc>) -> Toc {
    Toc {
        title: title.to_string(),
        href: href.map(str::to_string),
        children,
    }
}

pub fn leaf(title: &str, href: &str) -> Toc {
    toc(title, Some(href), vec![])
}

#[derive(Default)]
pub struct EpubBuilder {
    title: String,
    author: Option<String>,
    language: String,
    files: Vec<(String, String)>,
    images: Vec<(String, Vec<u8>)>,
    raw: Vec<(String, Vec<u8>)>,
    cover: Option<String>,
    nav: Option<Vec<Toc>>,
    ncx: Option<Vec<Toc>>,
    raw_body: bool,
    guide: Vec<(String, String)>,
    landmarks: Vec<(String, String)>,
}

impl EpubBuilder {
    pub fn new(title: &str) -> Self {
        Self {
            title: title.to_string(),
            language: "zh".to_string(),
            ..Self::default()
        }
    }

    pub fn author(mut self, a: &str) -> Self {
        self.author = Some(a.to_string());
        self
    }

    pub fn language(mut self, l: &str) -> Self {
        self.language = l.to_string();
        self
    }

    /// 加一个正文文件（放进 spine），`body` 是 `<body>` 里的内容。
    pub fn file(mut self, name: &str, body: &str) -> Self {
        self.files.push((name.to_string(), body.to_string()));
        self
    }

    pub fn image(mut self, name: &str, bytes: &[u8]) -> Self {
        self.images.push((name.to_string(), bytes.to_vec()));
        self
    }

    /// 加一个不进 manifest 的原样条目（路径相对 zip 根，比如 `META-INF/encryption.xml`）。
    pub fn raw(mut self, name: &str, bytes: &[u8]) -> Self {
        self.raw.push((name.to_string(), bytes.to_vec()));
        self
    }

    pub fn cover(mut self, image_name: &str) -> Self {
        self.cover = Some(image_name.to_string());
        self
    }

    /// EPUB 2 的 OPF `<guide><reference type href>`（href 相对 OPF）。
    pub fn guide(mut self, kind: &str, href: &str) -> Self {
        self.guide.push((kind.to_string(), href.to_string()));
        self
    }

    /// EPUB 3 nav 里的 `<nav epub:type="landmarks">`（href 相对 nav.xhtml）。需要同时有 nav。
    pub fn landmark(mut self, kind: &str, href: &str) -> Self {
        self.landmarks.push((kind.to_string(), href.to_string()));
        self
    }

    pub fn nav(mut self, entries: Vec<Toc>) -> Self {
        self.nav = Some(entries);
        self
    }

    pub fn ncx(mut self, entries: Vec<Toc>) -> Self {
        self.ncx = Some(entries);
        self
    }

    pub fn write(&self, path: &Path) {
        let file = std::fs::File::create(path).expect("建 EPUB 文件");
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        let mut put = |name: &str, data: &[u8]| {
            zip.start_file(name, opts).expect("zip start");
            zip.write_all(data).expect("zip write");
        };
        put("mimetype", b"application/epub+zip");
        put(
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        );
        put("OEBPS/content.opf", self.opf().as_bytes());
        for (name, body) in &self.files {
            put(&format!("OEBPS/{name}"), xhtml(body).as_bytes());
        }
        for (name, bytes) in &self.images {
            put(&format!("OEBPS/{name}"), bytes);
        }
        for (name, bytes) in &self.raw {
            put(name, bytes);
        }
        if let Some(nav) = &self.nav {
            let landmarks: String = self
                .landmarks
                .iter()
                .map(|(k, h)| format!(r#"<li><a epub:type="{k}" href="{h}">{k}</a></li>"#))
                .collect();
            let landmarks = if landmarks.is_empty() {
                String::new()
            } else {
                format!(r#"<nav epub:type="landmarks"><ol>{landmarks}</ol></nav>"#)
            };
            let body = format!(
                r#"<nav epub:type="toc" id="toc"><h1>目录</h1><ol>{}</ol></nav>{landmarks}"#,
                nav_items(nav)
            );
            put("OEBPS/nav.xhtml", xhtml(&body).as_bytes());
        }
        if let Some(ncx) = &self.ncx {
            let mut counter = 0;
            let points = ncx_points(ncx, &mut counter);
            let doc = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><docTitle><text>{}</text></docTitle><navMap>{points}</navMap></ncx>"#,
                self.title
            );
            put("OEBPS/toc.ncx", doc.as_bytes());
        }
        zip.finish().expect("zip finish");
    }

    fn opf(&self) -> String {
        let mut manifest = String::new();
        let mut spine = String::new();
        for (i, (name, _)) in self.files.iter().enumerate() {
            manifest.push_str(&format!(
                r#"<item id="f{i}" href="{name}" media-type="application/xhtml+xml"/>"#
            ));
            spine.push_str(&format!(r#"<itemref idref="f{i}"/>"#));
        }
        for (i, (name, _)) in self.images.iter().enumerate() {
            let props = if self.cover.as_deref() == Some(name) {
                r#" properties="cover-image""#
            } else {
                ""
            };
            manifest.push_str(&format!(
                r#"<item id="img{i}" href="{name}" media-type="image/jpeg"{props}/>"#
            ));
        }
        if self.nav.is_some() {
            manifest.push_str(r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#);
        }
        let toc_attr = if self.ncx.is_some() {
            manifest.push_str(
                r#"<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#,
            );
            r#" toc="ncx""#
        } else {
            ""
        };
        let author = self
            .author
            .as_ref()
            .map_or(String::new(), |a| format!("<dc:creator>{a}</dc:creator>"));
        let guide: String = self
            .guide
            .iter()
            .map(|(k, h)| format!(r#"<reference type="{k}" title="{k}" href="{h}"/>"#))
            .collect();
        let guide = if guide.is_empty() {
            String::new()
        } else {
            format!("<guide>{guide}</guide>")
        };
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{}</dc:title>{author}<dc:language>{}</dc:language></metadata><manifest>{manifest}</manifest><spine{toc_attr}>{spine}</spine>{guide}</package>"#,
            self.title, self.language
        )
    }
}

fn xhtml(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>t</title><style>p {{ color: red; }}</style></head><body>{body}</body></html>"#
    )
}

fn nav_items(entries: &[Toc]) -> String {
    entries
        .iter()
        .map(|e| {
            let label = match &e.href {
                Some(h) => format!(r#"<a href="{h}">{}</a>"#, e.title),
                None => format!("<span>{}</span>", e.title),
            };
            let kids = if e.children.is_empty() {
                String::new()
            } else {
                format!("<ol>{}</ol>", nav_items(&e.children))
            };
            format!("<li>{label}{kids}</li>")
        })
        .collect()
}

fn ncx_points(entries: &[Toc], counter: &mut u32) -> String {
    entries
        .iter()
        .map(|e| {
            *counter += 1;
            let src = e.href.clone().unwrap_or_default();
            let kids = ncx_points(&e.children, counter);
            format!(
                r#"<navPoint id="p{c}" playOrder="{c}"><navLabel><text>{}</text></navLabel><content src="{src}"/>{kids}</navPoint>"#,
                e.title,
                c = counter
            )
        })
        .collect()
}
