# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors

"""用同一份原创正文生成可复现的 EPUB 和带文字层的 PDF。"""

from html import escape
from pathlib import Path
from zipfile import ZipFile, ZipInfo

root = Path(__file__).resolve().parents[1] / "core/testdata/m3"
paragraphs = (root / "harbor.txt").read_text(encoding="ascii").strip().split("\n\n")

with ZipFile(root / "harbor.epub", "w") as book:
    def add(name, text):
        book.writestr(ZipInfo(name), text.encode("utf-8"))

    add("mimetype", "application/epub+zip")
    add("META-INF/container.xml", """<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>""")
    add("book.opf", """<package version="3.0" xmlns="http://www.idpf.org/2007/opf" unique-identifier="uid">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Harbor</dc:title>
<dc:language>en</dc:language><dc:identifier id="uid">harbor</dc:identifier>
<meta property="dcterms:modified">2026-12-22T00:00:00Z</meta></metadata>
<manifest><item id="chapter" href="text.xhtml" media-type="application/xhtml+xml"/>
<item id="nav" properties="nav" href="nav.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="chapter"/></spine></package>""")
    html = '<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>Harbor</title></head><body>'
    add("nav.xhtml", html + '<nav epub:type="toc"><ol><li><a href="text.xhtml">Harbor</a></li></ol></nav></body></html>')
    add("text.xhtml", html + "".join(f"<p>{escape(p)}</p>" for p in paragraphs) + "</body></html>")

stream = "BT /F1 12 Tf 50 735 Td 32 TL\n"
for p in paragraphs:
    assert not set(r"()\\").intersection(p)
    stream += f"({p}) Tj T*\n"
stream += "ET\n"
objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    f"<< /Length {len(stream)} >>\nstream\n{stream}endstream",
]
pdf = "%PDF-1.4\n"
xref = "xref\n0 6\n0000000000 65535 f \n"
for i, obj in enumerate(objects, 1):
    xref += f"{len(pdf):010} 00000 n \n"
    pdf += f"{i} 0 obj\n{obj}\nendobj\n"
pdf += xref + f"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{len(pdf)}\n%%EOF\n"
(root / "harbor.pdf").write_bytes(pdf.encode("ascii"))
