// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use aw_export::{ExportError, aac_lc_config};

#[test]
fn mono_24k() {
    assert_eq!(aac_lc_config(24_000, 1).unwrap(), [0x13, 0x08]);
}

#[test]
fn stereo_44_1k() {
    assert_eq!(aac_lc_config(44_100, 2).unwrap(), [0x12, 0x10]);
}

#[test]
fn stereo_48k() {
    assert_eq!(aac_lc_config(48_000, 2).unwrap(), [0x11, 0x90]);
}

#[test]
fn rejects_unsupported_rate() {
    assert!(matches!(
        aac_lc_config(23_000, 1),
        Err(ExportError::UnsupportedFormat { .. })
    ));
}

#[test]
fn rejects_bad_channel_count() {
    assert!(matches!(
        aac_lc_config(24_000, 0),
        Err(ExportError::UnsupportedFormat { .. })
    ));
    assert!(matches!(
        aac_lc_config(24_000, 8),
        Err(ExportError::UnsupportedFormat { .. })
    ));
}
