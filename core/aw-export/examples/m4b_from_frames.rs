// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! M0 端到端验收用：把 m4b-encode 输出的 AAC 帧封装成 M4B。
//! 用法：m4b_from_frames <in.aac> <in.sizes> <sample_rate> <out.m4b> <章节> <书名> <作者> [cover.jpg]
//! 章节格式："0=第一章;60000=第二章"（毫秒=标题）

use std::path::Path;
use std::process::ExitCode;

use aw_export::{Chapter, M4bMeta, aac_lc_config, write_m4b};

fn main() -> ExitCode {
    match run(&std::env::args().collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("错误：{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args.len() < 8 {
        return Err("用法：m4b_from_frames <in.aac> <in.sizes> <sample_rate> <out.m4b> <章节> <书名> <作者> [cover.jpg]".into());
    }
    let aac = std::fs::read(&args[1])?;
    let sizes: Vec<usize> = std::fs::read_to_string(&args[2])?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().parse())
        .collect::<Result<_, _>>()?;
    if sizes.iter().sum::<usize>() != aac.len() {
        return Err("帧大小之和和 AAC 文件长度不一致".into());
    }
    let mut offset = 0;
    let frames: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&n| {
            let f = aac[offset..offset + n].to_vec();
            offset += n;
            f
        })
        .collect();
    let sample_rate: u32 = args[3].parse()?;
    let chapters = parse_chapters(&args[5])?;
    let cover = args.get(8).map(std::fs::read).transpose()?;
    let meta = M4bMeta {
        title: args[6].clone(),
        author: args[7].clone(),
        cover,
        ..M4bMeta::default()
    };
    let asc = aac_lc_config(sample_rate, 1)?;
    write_m4b(
        Path::new(&args[4]),
        &frames,
        asc,
        sample_rate,
        &chapters,
        &meta,
    )?;
    println!(
        "写出 {}：{} 帧，{} 章",
        args[4],
        frames.len(),
        chapters.len()
    );
    Ok(())
}

fn parse_chapters(spec: &str) -> Result<Vec<Chapter>, Box<dyn std::error::Error>> {
    spec.split(';')
        .filter(|s| !s.is_empty())
        .map(|item| {
            let (ms, title) = item.split_once('=').ok_or("章节格式应为 毫秒=标题")?;
            Ok(Chapter {
                title: title.to_owned(),
                start_ms: ms.parse()?,
            })
        })
        .collect()
}
