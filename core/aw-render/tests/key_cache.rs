// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 缓存键、种子、声音选择与 WAV 缓存。

use std::collections::HashSet;

use aw_render::{
    AudioCache, KEY_VERSION, VOICE_VERSION, engine_language, render_key, resolve_voice,
    segment_seed,
};

fn pcm(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

#[test]
fn key_is_stable_hex_and_sensitive_to_every_field() {
    assert_eq!((KEY_VERSION, VOICE_VERSION), (2, 1));
    let base = render_key("你好。", "qwen3:Vivian", 1, "zh", 7, "p");
    assert_eq!(base, render_key("你好。", "qwen3:Vivian", 1, "zh", 7, "p"));
    assert_eq!(base.len(), 64);
    assert!(
        base.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    let variants = [
        render_key("你好！", "qwen3:Vivian", 1, "zh", 7, "p"),
        render_key("你好。", "qwen3:Ryan", 1, "zh", 7, "p"),
        render_key("你好。", "qwen3:Vivian", 2, "zh", 7, "p"),
        render_key("你好。", "qwen3:Vivian", 1, "en", 7, "p"),
        render_key("你好。", "qwen3:Vivian", 1, "zh", 8, "p"),
        render_key("你好。", "qwen3:Vivian", 1, "zh", 7, "q"),
    ];
    assert!(variants.iter().all(|k| *k != base));
    // 字段边界不歧义
    assert_ne!(
        render_key("ab", "c", 1, "zh", 0, "p"),
        render_key("a", "bc", 1, "zh", 0, "p")
    );
}

#[test]
fn seed_depends_on_book_text_and_nonce() {
    let s = segment_seed(42, "你好。", 0);
    assert_eq!(s, segment_seed(42, "你好。", 0));
    assert_ne!(s, segment_seed(43, "你好。", 0));
    assert_ne!(s, segment_seed(42, "你好！", 0));
    assert_ne!(s, segment_seed(42, "你好。", 1));
}

#[test]
fn voice_resolution_order() {
    assert_eq!(resolve_voice(Some("a"), Some("b"), Some("c"), "d"), "a");
    assert_eq!(resolve_voice(None, Some("b"), Some("c"), "d"), "b");
    assert_eq!(resolve_voice(None, None, Some("c"), "d"), "c");
    assert_eq!(resolve_voice(None, None, None, "d"), "d");
    // 空字符串视为未设置
    assert_eq!(resolve_voice(None, Some(""), None, "d"), "d");
}

#[test]
fn engine_language_names() {
    assert_eq!(engine_language("zh"), Some("chinese"));
    assert_eq!(engine_language("en"), Some("english"));
    assert_eq!(engine_language("fr"), None);
}

#[test]
fn write_then_probe_round_trips_as_16bit_mono() {
    let dir = tempfile::tempdir().unwrap();
    let cache = AudioCache::new(dir.path());
    let key = "ab".repeat(32);
    assert_eq!(cache.probe(&key), None);
    let samples: Vec<f32> = (0..24_000).map(|i| (i as f32 * 0.01).sin() * 1.5).collect();
    let ms = cache.write(&key, 24_000, &pcm(&samples)).unwrap();
    assert_eq!(ms, 1000);
    assert_eq!(cache.probe(&key), Some(1000));
    let path = cache.path(&key);
    assert!(path.ends_with(format!("cache/audio/ab/{key}.wav")));
    let reader = hound::WavReader::open(&path).unwrap();
    let spec = reader.spec();
    assert_eq!(
        (spec.channels, spec.sample_rate, spec.bits_per_sample),
        (1, 24_000, 16)
    );
    assert_eq!(spec.sample_format, hound::SampleFormat::Int);
    // 超出 [-1, 1] 的采样被夹住而不是回绕
    let max = reader
        .into_samples::<i16>()
        .map(Result::unwrap)
        .max()
        .unwrap();
    assert_eq!(max, i16::MAX);
    let names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec![format!("{key}.wav")]);
}

#[test]
fn truncated_file_is_not_a_hit() {
    let dir = tempfile::tempdir().unwrap();
    let cache = AudioCache::new(dir.path());
    let key = "cd".repeat(32);
    cache.write(&key, 24_000, &pcm(&[0.1; 2400])).unwrap();
    let bytes = std::fs::read(cache.path(&key)).unwrap();
    std::fs::write(cache.path(&key), &bytes[..20]).unwrap();
    assert_eq!(cache.probe(&key), None);
}

#[test]
fn gc_removes_unreferenced_and_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let cache = AudioCache::new(dir.path());
    let keep = "ab".repeat(32);
    let drop = "cd".repeat(32);
    cache.write(&keep, 24_000, &pcm(&[0.1; 2400])).unwrap();
    cache.write(&drop, 24_000, &pcm(&[0.1; 2400])).unwrap();
    let tmp = cache
        .path(&keep)
        .with_file_name(format!("{keep}.wav.tmp-1-1"));
    std::fs::write(&tmp, b"half").unwrap();
    let referenced: HashSet<String> = [keep.clone()].into_iter().collect();
    let stats = cache.gc(&referenced).unwrap();
    assert_eq!(stats.removed_files, 2);
    assert!(stats.removed_bytes > 4);
    assert!(cache.path(&keep).exists());
    assert!(!cache.path(&drop).exists());
    assert!(!tmp.exists());
    // 没有缓存目录时也不报错
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        AudioCache::new(empty.path())
            .gc(&referenced)
            .unwrap()
            .removed_files,
        0
    );
}

/// 跨段 I-4：清理前先算占用与可回收大小（不删任何文件），清理后可回收归零。
#[test]
fn usage_reports_total_and_reclaimable_without_deleting() {
    let dir = tempfile::tempdir().unwrap();
    let cache = AudioCache::new(dir.path());
    let keep = "ab".repeat(32);
    let drop = "cd".repeat(32);
    cache.write(&keep, 24_000, &pcm(&[0.1; 2400])).unwrap();
    cache.write(&drop, 24_000, &pcm(&[0.1; 4800])).unwrap();
    let tmp = cache
        .path(&keep)
        .with_file_name(format!("{keep}.wav.tmp-1-1"));
    std::fs::write(&tmp, b"half").unwrap();
    let keep_len = std::fs::metadata(cache.path(&keep)).unwrap().len();
    let drop_len = std::fs::metadata(cache.path(&drop)).unwrap().len();
    let referenced: HashSet<String> = [keep.clone()].into_iter().collect();

    let u = cache.usage(&referenced).unwrap();
    assert_eq!(u.total_files, 3);
    assert_eq!(u.total_bytes, keep_len + drop_len + 4);
    assert_eq!(u.reclaimable_files, 2);
    assert_eq!(u.reclaimable_bytes, drop_len + 4);
    assert!(cache.path(&drop).exists(), "算占用不能删文件");

    let stats = cache.gc(&referenced).unwrap();
    assert_eq!(stats.removed_bytes, u.reclaimable_bytes);
    let after = cache.usage(&referenced).unwrap();
    assert_eq!((after.total_bytes, after.reclaimable_bytes), (keep_len, 0));
    // 没有缓存目录时全是 0
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        AudioCache::new(empty.path()).usage(&referenced).unwrap(),
        aw_render::CacheUsage::default()
    );
}
