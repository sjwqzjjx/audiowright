// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 测试辅助：用代码现场生成最小的 MOBI（MOBI6，PalmDOC 压缩）和 AZW3（KF8）文件。
//! 只写读取器需要的结构：PDB 头、record0（PalmDOC + MOBI 头 + EXTH）、正文记录（带尾部数据）、
//! NCX 索引（INDX + TAGX + IDXT + CNCX），KF8 另有 SKEL / FRAG 索引和 FDST。

const NULL: u32 = 0xFFFF_FFFF;
const RECORD_SIZE: usize = 4096;
const MOBI_HEADER_LEN: usize = 264;
const INDX_HEADER_LEN: usize = 192;
/// 尾部数据标志：bit0 = multibyte，bit1 = 一个 trailing entry。
const EXTRA_FLAGS: u16 = 0b11;

/// 目录项：标题、深度（0 起）、指向的锚点 id（位置 = 含 `id="…"` 的那个标签的 `<`）。
#[derive(Clone)]
pub struct MobiToc {
    pub title: String,
    pub depth: u32,
    pub anchor: String,
}

pub fn mtoc(title: &str, depth: u32, anchor: &str) -> MobiToc {
    MobiToc {
        title: title.to_string(),
        depth,
        anchor: anchor.to_string(),
    }
}

#[derive(Clone)]
pub struct MobiBook {
    pub title: String,
    pub author: String,
    pub language: String,
    /// 每个元素是一个 HTML 文件的 `<body>` 内容（MOBI6 会拼成一个文件，中间加 pagebreak）。
    pub bodies: Vec<String>,
    pub toc: Vec<MobiToc>,
    /// PalmDOC 头里的加密类型（0 = 无，2 = Mobipocket DRM）。
    pub encryption: u16,
    /// 压缩：1 = 无，2 = PalmDOC，17480 = HUFF/CDIC（只写头，不真的压缩）。
    pub compression: u16,
    pub cover: Option<Vec<u8>>,
}

impl MobiBook {
    pub fn new(title: &str, author: &str, language: &str) -> Self {
        Self {
            title: title.into(),
            author: author.into(),
            language: language.into(),
            bodies: Vec::new(),
            toc: Vec::new(),
            encryption: 0,
            compression: 2,
            cover: None,
        }
    }

    pub fn body(mut self, html: &str) -> Self {
        self.bodies.push(html.to_string());
        self
    }

    pub fn toc(mut self, toc: Vec<MobiToc>) -> Self {
        self.toc = toc;
        self
    }

    /// MOBI6：一个 HTML，NCX 用 tag 1（filepos）。
    pub fn mobi6(&self) -> Vec<u8> {
        let inner = self.bodies.join("<mbp:pagebreak/>");
        let html = format!(
            r#"<html><head><guide><reference type="toc" title="目录" filepos=0000000000 /></guide></head><body>{inner}</body></html>"#
        );
        let bytes = html.into_bytes();
        let ncx: Vec<NcxRow> = self
            .toc
            .iter()
            .map(|t| NcxRow {
                title: t.title.clone(),
                depth: t.depth,
                pos: Pos::File(tag_start(&bytes, &t.anchor)),
            })
            .collect();
        self.package(6, &bytes, &ncx, None)
    }

    /// KF8：每个 body 一个文件（骨架 + 一个片段），NCX 用 tag 6（pos_fid）。另有一段 CSS 流。
    pub fn azw3(&self) -> Vec<u8> {
        let mut raw = Vec::new();
        let mut skels = Vec::new();
        let mut frags = Vec::new();
        for (i, body) in self.bodies.iter().enumerate() {
            let head = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>{}</title><link rel="stylesheet" href="kindle:flow:0001?mime=text/css"/></head><body aid="{i}">"#,
                self.title
            );
            let tail = "</body></html>";
            let pos = raw.len();
            raw.extend_from_slice(head.as_bytes());
            raw.extend_from_slice(tail.as_bytes());
            skels.push((pos, head.len() + tail.len()));
            frags.push((pos + head.len(), body.len()));
            raw.extend_from_slice(body.as_bytes());
        }
        let flow0 = raw.len();
        raw.extend_from_slice(b"p { margin: 0 }");
        let ncx: Vec<NcxRow> = self
            .toc
            .iter()
            .map(|t| {
                let (fid, off) = self
                    .bodies
                    .iter()
                    .enumerate()
                    .find_map(|(i, b)| {
                        b.find(&format!(r#"id="{}""#, t.anchor))
                            .map(|_| (i, tag_start(b.as_bytes(), &t.anchor)))
                    })
                    .expect("目录锚点存在");
                NcxRow {
                    title: t.title.clone(),
                    depth: t.depth,
                    pos: Pos::Fid(fid as u32, off as u32),
                }
            })
            .collect();
        let kf8 = Kf8 {
            skels,
            frags,
            flows: vec![(0, flow0), (flow0, raw.len())],
        };
        self.package(8, &raw, &ncx, Some(&kf8))
    }

    fn package(&self, version: u32, text: &[u8], ncx: &[NcxRow], kf8: Option<&Kf8>) -> Vec<u8> {
        let text_records: Vec<Vec<u8>> = text
            .chunks(RECORD_SIZE)
            .map(|chunk| {
                let mut rec = if self.compression == 2 {
                    palmdoc_compress(chunk)
                } else {
                    chunk.to_vec()
                };
                // multibyte：0 个重叠字节；再加一个 2 字节的 trailing entry（内容 0x81，大小 2）
                rec.push(0x00);
                rec.push(0x81);
                rec.push(0x82);
                rec
            })
            .collect();
        let mut records: Vec<Vec<u8>> = vec![Vec::new()]; // record0 占位
        records.extend(text_records);
        let first_non_book = records.len() as u32;
        let first_image = if let Some(c) = &self.cover {
            records.push(c.clone());
            first_non_book
        } else {
            NULL
        };
        let ncx_index = if ncx.is_empty() {
            NULL
        } else {
            let at = records.len() as u32;
            records.extend(ncx_index_records(ncx, kf8.is_some()));
            at
        };
        let (fdst, frag_index, skel_index) = match kf8 {
            Some(k) => {
                let frag_at = records.len() as u32;
                records.extend(frag_records(&k.frags));
                let skel_at = records.len() as u32;
                records.extend(skel_records(&k.skels));
                let fdst_at = records.len() as u32;
                records.push(fdst_record(&k.flows));
                (fdst_at, frag_at, skel_at)
            }
            None => (NULL, NULL, NULL),
        };
        let text_count = (records.len() as u32).min(first_non_book) - 1;
        records[0] = self.record0(
            version,
            text.len() as u32,
            text_count as u16,
            Header {
                first_non_book,
                first_image,
                ncx_index,
                fdst,
                frag_index,
                skel_index,
            },
        );
        pdb(&self.title, &records)
    }

    fn record0(&self, version: u32, text_len: u32, text_records: u16, h: Header) -> Vec<u8> {
        let mut r = Vec::new();
        put16(&mut r, self.compression);
        put16(&mut r, 0);
        put32(&mut r, text_len);
        put16(&mut r, text_records);
        put16(&mut r, RECORD_SIZE as u16);
        put16(&mut r, self.encryption);
        put16(&mut r, 0);
        r.resize(16 + MOBI_HEADER_LEN, 0);
        let exth = self.exth();
        let name_offset = 16 + MOBI_HEADER_LEN + exth.len();
        r.extend_from_slice(&exth);
        r.extend_from_slice(self.title.as_bytes());
        r.extend_from_slice(&[0, 0, 0, 0]);
        let set =
            |r: &mut Vec<u8>, at: usize, v: u32| r[at..at + 4].copy_from_slice(&v.to_be_bytes());
        r[16..20].copy_from_slice(b"MOBI");
        set(&mut r, 20, MOBI_HEADER_LEN as u32);
        set(&mut r, 24, 2);
        set(&mut r, 28, 65001);
        set(&mut r, 32, 12345);
        set(&mut r, 36, version);
        for at in (40..80).step_by(4) {
            set(&mut r, at, NULL);
        }
        set(&mut r, 80, h.first_non_book);
        set(&mut r, 84, name_offset as u32);
        set(&mut r, 88, self.title.len() as u32);
        set(&mut r, 104, version);
        set(&mut r, 108, h.first_image);
        set(&mut r, 128, 0x40);
        set(&mut r, 164, NULL);
        set(&mut r, 168, NULL);
        if version >= 8 {
            set(&mut r, 192, h.fdst);
            set(&mut r, 196, 2);
        } else {
            r[192..194].copy_from_slice(&1u16.to_be_bytes());
            r[194..196].copy_from_slice(&text_records.to_be_bytes());
            set(&mut r, 196, 1);
        }
        for at in [200, 208, 224] {
            set(&mut r, at, NULL);
        }
        set(&mut r, 240, u32::from(EXTRA_FLAGS));
        set(&mut r, 244, h.ncx_index);
        set(&mut r, 248, h.frag_index);
        set(&mut r, 252, h.skel_index);
        set(&mut r, 256, NULL);
        set(&mut r, 260, NULL);
        r
    }

    fn exth(&self) -> Vec<u8> {
        let mut items: Vec<(u32, Vec<u8>)> = vec![
            (100, self.author.as_bytes().to_vec()),
            (503, self.title.as_bytes().to_vec()),
            (524, self.language.as_bytes().to_vec()),
        ];
        if self.cover.is_some() {
            items.push((201, 0u32.to_be_bytes().to_vec()));
        }
        let mut body = Vec::new();
        for (t, v) in &items {
            put32(&mut body, *t);
            put32(&mut body, v.len() as u32 + 8);
            body.extend_from_slice(v);
        }
        let mut out = b"EXTH".to_vec();
        put32(&mut out, body.len() as u32 + 12);
        put32(&mut out, items.len() as u32);
        out.extend_from_slice(&body);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        out
    }
}

/// 一个索引条目：名字 + (tag, 值)。
type IndexRow = (Vec<u8>, Vec<(u8, Vec<u32>)>);

struct Header {
    first_non_book: u32,
    first_image: u32,
    ncx_index: u32,
    fdst: u32,
    frag_index: u32,
    skel_index: u32,
}

struct Kf8 {
    skels: Vec<(usize, usize)>,
    frags: Vec<(usize, usize)>,
    flows: Vec<(usize, usize)>,
}

enum Pos {
    File(usize),
    Fid(u32, u32),
}

struct NcxRow {
    title: String,
    depth: u32,
    pos: Pos,
}

/// 含 `id="anchor"` 的那个标签的 `<` 位置。
fn tag_start(html: &[u8], anchor: &str) -> usize {
    let needle = format!(r#"id="{anchor}""#);
    let at = html
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())
        .expect("锚点存在");
    html[..at]
        .iter()
        .rposition(|&b| b == b'<')
        .expect("标签开头")
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// 正向变长整数：7 位一组，高位在前，最后一个字节置 0x80。
fn vwi(mut x: u32) -> Vec<u8> {
    let mut groups = vec![(x & 0x7F) as u8 | 0x80];
    x >>= 7;
    while x > 0 {
        groups.push((x & 0x7F) as u8);
        x >>= 7;
    }
    groups.reverse();
    groups
}

/// PDB 容器：78 字节头 + 记录表 + 2 字节填充 + 记录。
pub fn pdb(name: &str, records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0u8; 78];
    let n = name.as_bytes();
    let len = n.len().min(31);
    out[..len].copy_from_slice(&n[..len]);
    out[60..68].copy_from_slice(b"BOOKMOBI");
    out[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
    let mut offset = 78 + records.len() * 8 + 2;
    for (i, r) in records.iter().enumerate() {
        put32(&mut out, offset as u32);
        put32(&mut out, (i as u32) * 2);
        offset += r.len();
    }
    out.extend_from_slice(&[0, 0]);
    for r in records {
        out.extend_from_slice(r);
    }
    out
}

/// 简单的 PalmDOC LZ77 压缩：贪心找 3–10 字节的回溯（距离 ≤ 2047），其余字面量。
pub fn palmdoc_compress(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if let Some((dist, len)) = best_match(input, i) {
            let v = 0x8000u16 | ((dist as u16) << 3) | (len as u16 - 3);
            put16(&mut out, v);
            i += len;
            continue;
        }
        let c = input[i];
        if c == b' ' && i + 1 < input.len() && (0x40..0x80).contains(&input[i + 1]) {
            out.push(input[i + 1] ^ 0x80);
            i += 2;
        } else if c == 0 || (0x09..0x80).contains(&c) {
            out.push(c);
            i += 1;
        } else {
            let end = (i + 8).min(input.len());
            let run: Vec<u8> = input[i..end].to_vec();
            out.push(run.len() as u8);
            out.extend_from_slice(&run);
            i = end;
        }
    }
    out
}

fn best_match(input: &[u8], i: usize) -> Option<(usize, usize)> {
    let max_len = 10.min(input.len() - i);
    if max_len < 3 {
        return None;
    }
    let mut best: Option<(usize, usize)> = None;
    for dist in 1..=i.min(2047) {
        let mut len = 0;
        while len < max_len && input[i - dist + len] == input[i + len] {
            len += 1;
        }
        if len >= 3 && best.is_none_or(|(_, l)| len > l) {
            best = Some((dist, len));
        }
    }
    best
}

/// TAGX：(tag, 每项值个数, 掩码, 结束标志)。
fn tagx(tags: &[(u8, u8, u8)]) -> Vec<u8> {
    let mut t = b"TAGX".to_vec();
    put32(&mut t, 12 + 4 * (tags.len() as u32 + 1));
    put32(&mut t, 1);
    for (tag, n, mask) in tags {
        t.extend_from_slice(&[*tag, *n, *mask, 0]);
    }
    t.extend_from_slice(&[0, 0, 0, 1]);
    t
}

/// 一组索引记录：头记录（含 TAGX）+ 一个数据记录 + 可选 CNCX 记录。
fn index_records(
    tags: &[(u8, u8, u8)],
    entries: &[IndexRow],
    cncx: Option<Vec<u8>>,
) -> Vec<Vec<u8>> {
    let mut head = b"INDX".to_vec();
    head.resize(INDX_HEADER_LEN, 0);
    head[4..8].copy_from_slice(&(INDX_HEADER_LEN as u32).to_be_bytes());
    head[24..28].copy_from_slice(&1u32.to_be_bytes());
    head[28..32].copy_from_slice(&65001u32.to_be_bytes());
    head[36..40].copy_from_slice(&(entries.len() as u32).to_be_bytes());
    head[52..56].copy_from_slice(&u32::from(cncx.is_some()).to_be_bytes());
    head.extend_from_slice(&tagx(tags));

    let mut data = b"INDX".to_vec();
    data.resize(INDX_HEADER_LEN, 0);
    data[4..8].copy_from_slice(&(INDX_HEADER_LEN as u32).to_be_bytes());
    let mut offsets = Vec::new();
    for (ident, values) in entries {
        offsets.push(data.len() as u16);
        data.push(ident.len() as u8);
        data.extend_from_slice(ident);
        let mut control = 0u8;
        let mut payload = Vec::new();
        for (tag, _, mask) in tags {
            if let Some((_, vals)) = values.iter().find(|(t, _)| t == tag) {
                control |= mask;
                for v in vals {
                    payload.extend(vwi(*v));
                }
            }
        }
        data.push(control);
        data.extend_from_slice(&payload);
    }
    while !data.len().is_multiple_of(4) {
        data.push(0);
    }
    let idxt = data.len() as u32;
    data[20..24].copy_from_slice(&idxt.to_be_bytes());
    data[24..28].copy_from_slice(&(entries.len() as u32).to_be_bytes());
    data.extend_from_slice(b"IDXT");
    for o in offsets {
        put16(&mut data, o);
    }
    let mut out = vec![head, data];
    out.extend(cncx);
    out
}

fn ncx_index_records(rows: &[NcxRow], kf8: bool) -> Vec<Vec<u8>> {
    let mut cncx = Vec::new();
    let mut label_at = Vec::new();
    for r in rows {
        label_at.push(cncx.len() as u32);
        cncx.extend(vwi(r.title.len() as u32));
        cncx.extend_from_slice(r.title.as_bytes());
    }
    let parents = parents(rows);
    let entries: Vec<IndexRow> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut v: Vec<(u8, Vec<u32>)> = vec![(3, vec![label_at[i]]), (4, vec![r.depth])];
            match r.pos {
                Pos::File(p) => v.push((1, vec![p as u32])),
                Pos::Fid(f, o) => v.push((6, vec![f, o])),
            }
            if let Some(p) = parents[i] {
                v.push((21, vec![p as u32]));
            }
            (format!("{i:03}").into_bytes(), v)
        })
        .collect();
    let tags: &[(u8, u8, u8)] = if kf8 {
        &[(3, 1, 0x01), (4, 1, 0x02), (6, 2, 0x04), (21, 1, 0x08)]
    } else {
        &[(1, 1, 0x01), (3, 1, 0x02), (4, 1, 0x04), (21, 1, 0x08)]
    };
    index_records(tags, &entries, Some(cncx))
}

fn parents(rows: &[NcxRow]) -> Vec<Option<usize>> {
    let mut stack: Vec<usize> = Vec::new();
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            while stack.len() > r.depth as usize {
                stack.pop();
            }
            let parent = stack.last().copied();
            stack.push(i);
            parent
        })
        .collect()
}

fn frag_records(frags: &[(usize, usize)]) -> Vec<Vec<u8>> {
    let mut cncx = Vec::new();
    cncx.extend(vwi(6));
    cncx.extend_from_slice(b"P-//*[");
    let entries: Vec<_> = frags
        .iter()
        .enumerate()
        .map(|(i, (insert, len))| {
            (
                format!("{insert:010}").into_bytes(),
                vec![
                    (2, vec![0]),
                    (3, vec![i as u32]),
                    (4, vec![i as u32]),
                    (6, vec![0, *len as u32]),
                ],
            )
        })
        .collect();
    index_records(
        &[(2, 1, 0x01), (3, 1, 0x02), (4, 1, 0x04), (6, 2, 0x08)],
        &entries,
        Some(cncx),
    )
}

fn skel_records(skels: &[(usize, usize)]) -> Vec<Vec<u8>> {
    let entries: Vec<_> = skels
        .iter()
        .enumerate()
        .map(|(i, (pos, len))| {
            (
                format!("SKEL{i:010}").into_bytes(),
                vec![(1, vec![1]), (6, vec![*pos as u32, *len as u32])],
            )
        })
        .collect();
    index_records(&[(1, 1, 0x01), (6, 2, 0x02)], &entries, None)
}

fn fdst_record(flows: &[(usize, usize)]) -> Vec<u8> {
    let mut r = b"FDST".to_vec();
    put32(&mut r, 12);
    put32(&mut r, flows.len() as u32);
    for (s, e) in flows {
        put32(&mut r, *s as u32);
        put32(&mut r, *e as u32);
    }
    r
}
