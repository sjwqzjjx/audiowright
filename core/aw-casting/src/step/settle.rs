// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 一次判定后的复核。原文写明“某某说”且是名单里的人时直接采用，不问模型。
//! 其余可疑的句子（拿不准、未知、与规则线索矛盾、在叫自己的名字）放回原文，
//! 带着其余句子的结果让模型思考后再判。复核只能从名单里选人；没结论的句子留给审核。

use aw_cloud::LlmJsonRequest;
use aw_text::Lang;

use super::open::{Opened, agrees};
use super::{LineCast, OUTPUT_LIMIT, StepError, StepRun, ask, request};
use crate::prompt::{lines_user, speaker_system};
use crate::schema::{DOUBTFUL, SURE, parse_settled, settle_schema};
use crate::{Batch, HintSource, Roster, RuleHint};

/// 复核后认定的句子：过审核阈值，但低于一次就确定的。
const SETTLED: f32 = 0.85;
/// 低于它的句子要复核，与审核阈值相同。
const ENOUGH: f32 = 0.8;

/// 身份说明里的称呼最多这么长。
const MAX_TITLE: usize = 6;

const INTRO_ZH: &str = "你在核对有声书的说话人。编号后写着 <名字> 的台词已有较可信的结果；写着 <?> 的还没有定论，只判断这些。把一来一回的对话连起来看：谁问谁答、称呼的是谁、紧挨着的动作是谁做的，结果要和前后句说得通。";
const INTRO_EN: &str = "You check the speakers for an audiobook. Lines marked <name> already have a fairly reliable speaker; lines marked <?> are still open. Decide only the open ones. Read each exchange as a whole: who asks, who answers, who is addressed, who acts just before. The result must fit the lines before and after.";
const OUTPUT_ZH: &str = "输出 JSON：who 为每个 <?> 的台词编号写说话人，名字从【说话人列表】里原样选，实在无法判断时写“未知”；doubt 列出仍拿不准的编号。";
const OUTPUT_EN: &str = "Output JSON: who gives the speaker of every <?> line number, copied exactly from the [Speakers] list, or \"Unknown\" if it truly cannot be determined; doubt lists the numbers you still are not sure about.";

/// 没有可疑的句子就不发请求。答案不能用时保留原判、降低把握，不让整批失败。
pub(super) async fn settle(
    run: &StepRun<'_, impl AsyncFn(LlmJsonRequest) -> Result<String, StepError>>,
    lang: Lang,
    batch: &Batch,
    hints: &[Option<RuleHint>],
    opened: &mut Opened,
) -> Result<(), StepError> {
    follow_tags(hints, opened);
    // 台词编号（从 1 起）与它在 `lines` 里的下标
    let numbered: Vec<usize> = (0..opened.lines.len())
        .filter(|&i| opened.lines[i].is_some())
        .collect();
    let doubtful = |i: usize| {
        let cast = opened.lines[i].as_ref();
        opened.suspect.contains(&i)
            || cast.is_some_and(|c| c.speaker.is_none() || c.confidence < ENOUGH)
            || cast
                .and_then(|c| c.speaker.as_deref())
                .is_some_and(|s| calls_self(&opened.work, s, &batch.lines[i].text))
    };
    let open: Vec<usize> = (1..=numbered.len())
        .filter(|d| doubtful(numbered[d - 1]))
        .collect();
    if open.is_empty() {
        return Ok(());
    }
    let marks: Vec<String> = numbered
        .iter()
        .enumerate()
        .map(|(k, &i)| {
            let sure = opened.lines[i].as_ref().and_then(|c| c.speaker.clone());
            sure.filter(|_| !open.contains(&(k + 1)))
                .unwrap_or_else(|| "?".into())
        })
        .collect();
    let speakers = super::speakers(&opened.work, batch, hints, &opened.found);
    let names: Vec<&str> = speakers.iter().map(|e| e.name.as_str()).collect();
    let (intro, output) = match lang {
        Lang::En => (INTRO_EN, OUTPUT_EN),
        _ => (INTRO_ZH, OUTPUT_ZH),
    };
    let max_tokens =
        (400 + 20 * u32::try_from(open.len()).unwrap_or(u32::MAX / 40)).min(OUTPUT_LIMIT);
    let req = request(
        speaker_system(lang, intro, output),
        lines_user(lang, batch, hints, &speakers, &marks),
        "casting_lines",
        settle_schema(&open),
        max_tokens,
    );
    let asking = ask(run, lang, req, 1, |raw| parse_settled(raw, &open));
    let answer = match tokio::time::timeout(run.review_timeout, asking).await {
        Ok(Ok(answer)) => Some(answer),
        Err(_) | Ok(Err(StepError::Invalid(_) | StepError::Budget)) => None,
        // 断网、限流：暂停任务。一次判定的应答已在缓存里，续跑时只补复核
        Ok(Err(e)) => return Err(e),
    };
    let mut answer = answer.into_iter().flatten();
    for d in &open {
        let i = numbered[d - 1];
        let Some(cast) = opened.lines[i].as_mut() else {
            continue;
        };
        let judged = answer.next();
        *cast = after(cast, judged, |name| {
            let known = names.contains(&name).then_some(name).or_else(|| {
                let e = opened.work.resolve(name)?;
                Some(e.name.as_str())
            })?;
            let agreed = agrees(&opened.work, known, &hints[i]);
            Some((known.to_owned(), agreed))
        });
    }
    Ok(())
}

/// 紧挨引号的说话标签写着名单里的人：比模型可靠，直接采用。
/// 当场才有意义的称呼（“少年说”）可能指好几个人，不在此列。
fn follow_tags(hints: &[Option<RuleHint>], opened: &mut Opened) {
    let Opened {
        lines,
        suspect,
        work,
        ..
    } = opened;
    for (i, (cast, hint)) in lines.iter_mut().zip(hints).enumerate() {
        let (Some(cast), Some(hint)) = (cast, hint) else {
            continue;
        };
        if !matches!(
            hint.source,
            Some(HintSource::TagBefore | HintSource::TagAfter)
        ) || hint.strength < crate::rules::TAG_STRENGTH
        {
            continue;
        }
        let said = hint.candidate.as_deref().and_then(|n| work.resolve(n));
        if let Some(e) = said.filter(|e| !work.is_local(&e.name)) {
            cast.speaker = Some(e.name.clone());
            cast.confidence = SURE;
            suspect.retain(|s| *s != i);
        }
    }
}

/// 台词在叫说话人自己的名字或身份（“大师兄！！”），多半判反了。
fn calls_self(work: &Roster, speaker: &str, text: &str) -> bool {
    work.resolve(speaker).is_some_and(|e| {
        let mut names = std::iter::once(&e.name).chain(&e.aliases);
        let title = crate::rules::opening(text);
        names.any(|n| crate::rules::addresses(text, n))
            || ((2..=MAX_TITLE).contains(&title.chars().count()) && e.description.ends_with(title))
    })
}

/// 一句的新结果。`check` 核对名字，返回（名单里的名字，是否与规则线索一致）。
fn after(
    old: &LineCast,
    judged: Option<(String, bool)>,
    check: impl Fn(&str) -> Option<(String, bool)>,
) -> LineCast {
    let keep = LineCast {
        confidence: old.confidence.min(DOUBTFUL),
        ..old.clone()
    };
    let Some((name, doubt)) = judged else {
        return keep;
    };
    match check(&name) {
        Some((speaker, agreed)) => LineCast {
            speaker: Some(speaker),
            confidence: if agreed && !doubt { SETTLED } else { DOUBTFUL },
            ..old.clone()
        },
        None => keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Line, LineKind};
    use aw_project::Emotion;

    #[test]
    fn a_line_calling_out_the_speakers_own_title_is_suspicious() {
        let people = r#"{"characters":[{"name":"宁如玉","aliases":["老宁"],"gender":"male","age":"adult","description":"戏道古藏大师兄"}]}"#;
        let work = Roster::new(crate::parse_roster(people).unwrap());
        for (text, own) in [
            ("“大师兄！！”", true),
            ("“老宁，走。”", true),
            ("“好。”", false),
            ("“我是大师兄。”", false),
            ("“小师弟，你来了。”", false),
        ] {
            assert_eq!(calls_self(&work, "宁如玉", text), own, "{text}");
        }
    }

    #[tokio::test]
    async fn a_hanging_second_look_keeps_the_first_answer_for_review() {
        let send = async |_: LlmJsonRequest| std::future::pending().await;
        let mut run = StepRun::new(send, None, "", false);
        run.review_timeout = std::time::Duration::from_millis(30);
        let line = Line {
            kind: LineKind::Dialogue,
            para: 1,
            text: "“谁？”".into(),
            segment_ids: vec![1],
            note: None,
        };
        let batch = crate::make_batches(1, &[line], 4, 0).remove(0);
        let people = r#"{"characters":[{"name":"林舟","aliases":[],"gender":"male","age":"adult","description":""}]}"#;
        let mut opened = Opened {
            lines: vec![Some(LineCast {
                speaker: Some("林舟".into()),
                emotion: Emotion::Neutral,
                intensity: 0.5,
                confidence: SURE,
            })],
            suspect: vec![0],
            found: Vec::new(),
            work: Roster::new(crate::parse_roster(people).unwrap()),
            raw: Vec::new(),
        };
        settle(&run, Lang::Zh, &batch, &[None], &mut opened)
            .await
            .unwrap();
        let cast = opened.lines[0].as_ref().unwrap();
        assert_eq!(cast.speaker.as_deref(), Some("林舟"));
        assert_eq!(cast.confidence, DOUBTFUL);
    }
}
