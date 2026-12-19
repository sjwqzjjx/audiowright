// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use thiserror::Error;

/// 导入失败的原因。信息是中文，可以直接显示。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ImportError {
    #[error("不支持的文件格式（支持 EPUB、MOBI、AZW3、PDF、TXT、Markdown）")]
    UnsupportedFormat,
    /// 认得这种文件，但其中的某种写法暂不支持（Topaz、HUFF 压缩、没有文字层的 PDF 等）。
    #[error("{0}")]
    Unsupported(String),
    #[error("文件已损坏：{0}")]
    Corrupt(String),
    #[error("这本书有 DRM 版权保护，无法导入（请使用没有加密的版本）")]
    Protected,
    #[error("无法识别文件编码：{0}")]
    Encoding(String),
    #[error("读取文件失败：{0}")]
    Io(String),
    #[error("已取消")]
    Cancelled,
}

impl From<std::io::Error> for ImportError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(aw_text::sys_error::io_message(&e))
    }
}
