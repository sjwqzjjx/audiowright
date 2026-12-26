// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 本机扫描全书人名（纯函数，每次只看一章）。只求找全，准不准由 AI 整理时判断。
//! 第一遍计数选出候选；第二遍取代表片段、首次出现处和两两同现的位置。

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use aho_corasick::{AhoCorasick, MatchKind};
use aw_text::Lang;
use regex::Regex;

use crate::roster::{is_contextual, whole_word};
use crate::rules::{Tag, pick};

/// 进入 AI 整理的候选上限，其余在逐章判定时按新角色发现。
pub(crate) const MAX_CANDIDATES: usize = 400;
/// 每个候选带几段原文。
const EXCERPTS: usize = 4;
/// 片段在名字两侧各取多少字，合计约 70 字。
const EXCERPT_SIDE: usize = 34;
/// 两个名字相距多少字以内算同现。
const NEAR: usize = 60;
const PAIR_PLACES: usize = 2;
/// 出现太少的写法不值得单独问，留给逐章判定。
const MIN_MENTIONS: u32 = 3;
const MIN_TAGS: u32 = 2;
/// 短名比多一个字的写法常见这么多倍时，长的不算名字。
const EXTRA_CHAR: u32 = 20;

/// 常见姓氏。“东、平、明、时、从、向、连、边、全、万”这类更常作普通字的不收，这些人靠说话标签找到。
const SURNAMES: &str = "赵钱孙李周吴郑王冯陈褚卫蒋沈韩杨朱秦许何吕施张孔曹严魏陶姜戚谢邹喻窦章苏潘葛范彭郎鲁韦\
昌苗凤花方俞任袁柳鲍史唐费廉岑薛雷贺倪汤滕殷罗毕郝邬安乐傅皮卞齐康伍余元顾孟黄穆萧尹姚邵湛汪祁毛禹狄米贝臧戴\
宋茅庞熊纪舒屈项祝董梁杜阮蓝闵席季麻强贾路娄江童颜郭梅林刁钟徐邱骆高夏蔡田樊胡凌霍虞柯卢莫房解应宗丁宣邓郁洪包\
诸左石崔吉龚程邢裴陆荣翁荀甄曲封储靳段焦巴牧谷车侯宓班仰秋仲伊宫宁仇栾甘厉祖武符刘景詹束龙叶幸司黎薄印白蒲邰\
鄂索咸籍赖卓蔺屠蒙池乔阴胥苍闻党翟谭贡劳逄姬申扶堵冉宰雍桑桂濮牛寿燕冀浦尚农温别庄晏柴瞿阎慕习艾鱼容古易\
廖庾终暨居衡步耿满弘匡国寇广禄阙欧利蔚隆师巩聂晁勾敖融冷辛阚简饶曾沙养鞠须丰巢关查荆红游竺权盖益桓公\
趙錢孫吳鄭馮陳衛蔣韓楊許呂張嚴陶謝鄒竇蘇魯韋鳳費賀湯羅畢鄔樂傅齊顧黃蕭貝龐紀項閔賈婁顏鐘駱盧應鄧陸榮靳儲劉葉龍喬陰聞黨譚貢勞翟溫莊閻魚廖滿廣歐師鞏聶簡饒關遊";

const COMPOUND: &[&str] = &[
    "欧阳", "歐陽", "上官", "司马", "司馬", "诸葛", "諸葛", "东方", "東方", "独孤", "獨孤", "南宫",
    "南宮", "慕容", "皇甫", "尉迟", "尉遲", "公孙", "公孫", "轩辕", "軒轅", "令狐", "宇文", "长孙",
    "長孫", "司徒", "司空", "夏侯", "端木", "百里", "西门", "西門", "纳兰", "納蘭", "闻人", "聞人",
];

/// 名字里不会出现的字：紧跟在短名后面时，说明多取了一个字。
const NOT_IN_NAMES: &str = "的了是在说道和也就都不又却着过很把被给让向从对跟与及或但而则便还再才只已曾将会能可要想看听问\
笑走来去到个们这那哪什么吗呢吧啊呀嘛没有我你他她它其之所以为因于等些上下里外前后左右中间时候點点頭头身手眼脸心声聲話话\
見见說過給讓從對問還會來們這裡裏兩两几多少一二三四五六七八九十，。";

/// 以姓氏字开头的常用词。
const COMMON_WORDS: &[&str] = &[
    "方向", "方法", "方式", "方面", "方便", "方才", "方圆", "任务", "任何", "任由", "任凭", "任意",
    "周围", "周身", "周边", "周遭", "周期", "周末", "高兴", "高大", "高速", "高度", "高空", "高手",
    "高级", "高中", "高台", "高声", "白色", "白天", "白衣", "白发", "白骨", "白光", "黄色", "黄金",
    "黄昏", "黄泉", "红色", "红衣", "红光", "红布", "蓝色", "安静", "安全", "安排", "安慰", "安心",
    "安稳", "安置", "安然", "温柔", "温度", "温和", "温暖", "满脸", "满意", "满是", "满足", "满地",
    "全部", "全身", "全都", "全力", "全球", "全场", "全城", "全员", "国家", "国王", "公司", "公开",
    "公子", "公主", "公平", "公寓", "公路", "关系", "关于", "关心", "关键", "关上", "关门", "关注",
    "关闭", "关掉", "利用", "利益", "利刃", "强大", "强烈", "强行", "强者", "强壮", "连忙", "连续",
    "连接", "应该", "应当", "应对", "应付", "解决", "解释", "解开", "解除", "车辆", "车厢", "车子",
    "车门", "车上", "车站", "万一", "万分", "万人", "终于", "终究", "终点", "石头", "石门", "石块",
    "石碑", "石阶", "花纹", "花园", "花瓣", "江湖", "江面", "江水", "江南", "林子", "林中", "林间",
    "古老", "古怪", "古代", "古籍", "容易", "容貌", "居然", "居民", "居住", "步伐", "步步", "边缘",
    "边界", "路上", "路边", "路口", "路过", "路线", "武器", "武功", "武者", "武力", "农村", "宫殿",
    "宫中", "左右", "左手", "左侧", "左边", "包括", "包围", "包裹", "包厢", "计划", "纪律", "纪录",
    "纪念", "章节", "常见", "成功", "成为", "金色", "金属", "龙头", "龙虾", "牛肉", "师父", "师傅",
    "师兄", "师弟", "师姐", "师妹", "师尊", "师门", "尚未", "幸好", "幸运", "幸福", "向前", "向着",
    "向后", "越来", "越发", "易容", "索性", "须臾", "凌晨", "凌空", "凌厉", "冷冷", "冷笑", "冷静",
    "冷漠", "冷汗", "冷哼", "冷淡", "冷声", "严肃", "严重", "严厉", "严格", "何况", "何时", "何人",
    "何事", "何必", "何处", "云层", "云雾", "舒服", "平静", "项目", "房间", "房子", "房门", "房屋",
    "房东", "康复", "封锁", "封闭", "游戏", "游客", "段时", "段距", "查看", "查找", "权利", "权力",
    "阴影", "阴沉", "阴冷", "阴森", "景象", "景色", "印象", "印记", "毕竟", "毕业", "史上", "空气",
    "柳叶", "别人", "别的", "别说", "广场", "广播", "广告", "养成", "益处", "隆隆", "融合", "融入",
    "庄园", "庄严", "乐园", "乐器", "闻言", "闻到", "申请", "申时", "班长", "班级", "全体", "秋天",
    "夏天", "古城", "谷底", "寿命", "屈服", "祖先", "祖宗", "储物", "束缚", "荣耀", "荣幸", "熊熊",
    "黎明", "雷电", "雷霆", "雷鸣", "龙卷", "鱼儿", "梅花", "兰花", "童年", "滕蔓", "席卷", "习惯",
    "习俗", "尹始", "司机", "司令", "党员", "蒙面", "蒙住", "麻烦", "麻木", "麻绳", "齐齐", "齐声",
    "皮肤", "皮鞋", "贝壳", "米粒", "毛巾", "毛病", "汤圆", "唐突", "费劲", "费力", "贺喜", "祝福",
    "祝贺", "许多", "许久", "许是", "施展", "施加", "孔洞", "元素", "元气", "余光", "余波", "顾客",
    "顾及", "顾虑", "江山", "钟声", "钟头", "钟表", "胡同", "胡说", "胡子", "胡乱", "莫名", "莫非",
    "莫大", "丰富", "丰厚", "巴掌", "曲折", "曲线", "牧场", "侯爷", "仰头", "仰望", "伊始", "宁静",
    "宁愿", "仇恨", "仇人", "甘心", "厉害", "符文", "符号", "符合", "叶子", "叶片", "薄薄", "从前",
    "从来", "从此", "从容", "池水", "池塘", "苍白", "苍老", "苍穹", "劳动", "扶着", "扶手", "扶住",
    "燕子", "桑树", "柴火", "艾草", "弘扬", "简单", "简直", "曾经", "沙哑", "沙发", "沙漠", "沙子",
    "荆棘", "盖上", "公里", "戏台", "单手", "单纯", "乐声",
];

/// 句首大写不算名字，这些词在句中大写也不算。
const EN_COMMON: &[&str] = &[
    "I",
    "The",
    "A",
    "An",
    "And",
    "But",
    "Or",
    "If",
    "In",
    "On",
    "At",
    "Of",
    "To",
    "He",
    "She",
    "It",
    "We",
    "You",
    "They",
    "His",
    "Her",
    "My",
    "Your",
    "Our",
    "Their",
    "This",
    "That",
    "These",
    "Those",
    "There",
    "Then",
    "When",
    "Where",
    "What",
    "Who",
    "Why",
    "How",
    "Yes",
    "No",
    "Not",
    "Oh",
    "Ah",
    "Well",
    "Now",
    "God",
    "Sir",
    "Madam",
    "Lord",
    "Lady",
    "Miss",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
    "English",
    "French",
    "German",
    "Christmas",
    "Chapter",
];

const EN_TITLES: &[&str] = &[
    "Mr", "Mrs", "Ms", "Miss", "Dr", "Sir", "Lady", "Lord", "Madam", "Madame", "Monsieur",
];

static EN_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:[A-Z]{1,3}-?\d{1,5}\b|(?:Agent|Number|Subject|Unit|Player|Prisoner|Patient|Officer)\s+\d{1,4}\b|(?:(?:Mr|Mrs|Ms|Miss|Dr|Sir|Lady|Lord|Madam|Madame|Monsieur|Captain|Aunt|Uncle|Professor|Father|Mother|Colonel|Major|Inspector)\.?\s+)?[A-Z][a-zA-Z]*[a-z](?:[-’'][A-Z][a-z]+)?(?:\s+(?:de\s+|von\s+|of\s+)?[A-Z][a-z]+(?:[-’'][A-Z][a-z]+)?){0,2})",
    )
    .expect("英文名字规则")
});

/// 一句正文：（句子编号，段落，是否台词，文字）。
pub(crate) type Sentence = (i64, u32, bool, String);

/// 同段的句子拼成一段，记下每句的起点。
pub(crate) struct Paragraph {
    pub text: String,
    /// （起点字节，句子编号）
    starts: Vec<(usize, i64)>,
    /// 说话标签给出的名字
    tags: Vec<String>,
}

pub(crate) fn paragraphs(body: &[Sentence], lang: Lang) -> Vec<Paragraph> {
    body.chunk_by(|a, b| a.1 == b.1)
        .map(|part| {
            let mut text = String::new();
            let mut starts = Vec::with_capacity(part.len());
            for (id, _, _, s) in part {
                if lang == Lang::En && !text.is_empty() {
                    text.push(' ');
                }
                starts.push((text.len(), *id));
                text.push_str(s.trim());
            }
            Paragraph {
                text,
                starts,
                tags: tags(part, lang),
            }
        })
        .collect()
}

/// 紧挨台词的旁白里“某某说”的某某。与逐句线索用同一套规则。
fn tags(part: &[Sentence], lang: Lang) -> Vec<String> {
    let runs: Vec<&[Sentence]> = part.chunk_by(|a, b| a.2 == b.2).collect();
    let mut out = Vec::new();
    for (i, run) in runs.iter().enumerate().filter(|(_, r)| !r[0].2) {
        let sides = [
            // 引号前看最后一句，引号后看第一句
            (i + 1 < runs.len(), run.last(), false),
            (i > 0, run.first(), true),
        ];
        for (_, sentence, after) in sides.into_iter().filter(|s| s.0) {
            let Some((.., text)) = sentence else { continue };
            if after && text.trim_end().ends_with(['：', ':']) {
                continue;
            }
            if let Tag::Name(name) = pick(text, lang, after)
                && !is_contextual(&name)
                && !out.contains(&name)
            {
                out.push(name);
            }
        }
    }
    out
}

#[derive(Default)]
struct Gram {
    count: u32,
    left: Vec<char>,
    right: Vec<char>,
}

/// 只需要知道够不够多样，记到上限为止。
const DIVERSITY: usize = 5;

impl Gram {
    fn see(&mut self, left: char, right: char) {
        self.count += 1;
        for (set, c) in [(&mut self.left, left), (&mut self.right, right)] {
            if set.len() < DIVERSITY && !set.contains(&c) {
                set.push(c);
            }
        }
    }
}

/// 第一遍：计数。
pub(crate) struct Scanner {
    lang: Lang,
    surnames: HashSet<char>,
    grams: HashMap<[char; 4], Gram>,
    tags: HashMap<String, u32>,
    actors: super::acting::Actors,
    /// 英文：（句中次数，全部次数）
    words: HashMap<String, (u32, u32)>,
}

impl Scanner {
    pub fn new(lang: Lang) -> Self {
        Self {
            lang,
            surnames: SURNAMES.chars().filter(|c| !c.is_whitespace()).collect(),
            grams: HashMap::new(),
            tags: HashMap::new(),
            actors: Default::default(),
            words: HashMap::new(),
        }
    }

    pub fn add(&mut self, chapter: &[Paragraph]) {
        for p in chapter {
            for t in &p.tags {
                *self.tags.entry(t.clone()).or_default() += 1;
            }
            if self.lang == Lang::En {
                self.english(&p.text);
            } else {
                self.chinese(&p.text);
                self.actors.add(&p.text);
            }
        }
    }

    fn chinese(&mut self, text: &str) {
        let c: Vec<char> = text.chars().collect();
        let han = |i: usize| {
            c.get(i)
                .is_some_and(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
        };
        for i in 0..c.len() {
            let compound =
                i + 1 < c.len() && COMPOUND.iter().any(|w| w.chars().eq([c[i], c[i + 1]]));
            let base = if compound {
                2
            } else if self.surnames.contains(&c[i]) {
                1
            } else {
                continue;
            };
            let left = i.checked_sub(1).map_or('\n', |j| c[j]);
            for len in base + 1..=base + 2 {
                if !(i..i + len).all(han) {
                    break;
                }
                let mut key = ['\0'; 4];
                key[..len].copy_from_slice(&c[i..i + len]);
                let right = c.get(i + len).copied().unwrap_or('\n');
                self.grams.entry(key).or_default().see(left, right);
            }
        }
    }

    fn english(&mut self, text: &str) {
        let title = |w: &str| EN_TITLES.contains(&w.trim_end_matches('.'));
        let (mut at, mut dropped) = (0, false);
        while let Some(m) = EN_NAME.find_at(text, at) {
            // “Then Holmes”“The Duke”：句首的普通词不算名字的一部分，从下一个词重新找
            let words: Vec<(usize, &str)> = m
                .as_str()
                .split_whitespace()
                .map(|w| (w.as_ptr() as usize - text.as_ptr() as usize, w))
                .collect();
            if words.len() > 1 && EN_COMMON.contains(&words[0].1) && !title(words[0].1) {
                (at, dropped) = (words[1].0, true);
                continue;
            }
            // “Watson Mrs. Hudson”：后面的称谓属于下一个名字
            let end = words[1..]
                .iter()
                .find(|w| title(w.1))
                .map_or(m.end(), |w| w.0);
            at = end;
            let name = text[m.start()..end].trim_end();
            let after_common = std::mem::take(&mut dropped);
            let name = name.trim_end_matches("’s").trim_end_matches("'s");
            if EN_COMMON.contains(&name) || name.chars().count() < 2 {
                continue;
            }
            let before = text[..m.start()].trim_end();
            let inside = after_common
                || before
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_alphanumeric() || matches!(c, ',' | ';' | '-' | '—'));
            let n = self.words.entry(name.to_owned()).or_default();
            n.0 += u32::from(inside);
            n.1 += 1;
        }
    }

    /// 得分最高的至多 `limit` 个。`known`（工程里已有的名字和别名）一定在内。
    pub fn finish(self, known: &[String], limit: usize) -> Vec<String> {
        let mut score: HashMap<String, u32> = HashMap::new();
        for (name, n) in &self.tags {
            if *n >= MIN_TAGS && crate::schema::valid_name(name) && !self.one_too_many(name) {
                // 说过话的人比只被提到的更要紧
                *score.entry(name.clone()).or_default() += n * 5;
            }
        }
        for (name, n) in self.actors.finish() {
            if crate::schema::valid_name(&name) && !self.one_too_many(&name) {
                *score.entry(name).or_default() += n * 3;
            }
        }
        for (name, n) in self.untagged() {
            *score.entry(name).or_default() += n;
        }
        let known: HashSet<&String> = known.iter().collect();
        let mut names: Vec<(bool, u32, String)> = score
            .into_iter()
            .filter(|(n, _)| !is_contextual(n) && !crate::prompt::is_reserved_name(n))
            .map(|(n, s)| (known.contains(&n), s, n))
            .collect();
        let found: HashSet<String> = names.iter().map(|n| n.2.clone()).collect();
        names.extend(
            known
                .iter()
                .filter(|n| !n.is_empty() && !found.contains(**n) && !is_contextual(n))
                .map(|n| (true, 0, (*n).clone())),
        );
        names.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        names.truncate(limit);
        names.into_iter().map(|n| n.2).collect()
    }

    /// “陈伶微”：去掉末字的写法常见得多，说明标签多截了一个字。
    fn one_too_many(&self, name: &str) -> bool {
        let c: Vec<char> = name.chars().collect();
        let Some((_, short)) = c.split_last().filter(|(_, s)| (2..=4).contains(&s.len())) else {
            return false;
        };
        let mut key = ['\0'; 4];
        key[..short.len()].copy_from_slice(short);
        let common = self.grams.get(&key).map_or(0, |g| g.count);
        let mut long = 0;
        if c.len() <= 4 {
            key[..c.len()].copy_from_slice(&c);
            long = self.grams.get(&key).map_or(0, |g| g.count);
        }
        long > 0 && common > long.saturating_mul(EXTRA_CHAR)
    }

    /// 没有说话标签、按出现规律找到的名字。
    fn untagged(&self) -> Vec<(String, u32)> {
        if self.lang == Lang::En {
            return self
                .words
                .iter()
                // 主要在句首出现的多半是普通词
                .filter(|(_, (inside, all))| *inside >= MIN_MENTIONS && inside * 4 >= *all)
                .map(|(n, (_, all))| (n.clone(), *all))
                .collect();
        }
        let shorter = |key: &[char; 4], len: usize| {
            let mut k = *key;
            k[len - 1] = '\0';
            self.grams.get(&k).map_or(0, |g| g.count)
        };
        // 短名后面几乎总跟着同一个字时，短名只是长名的前半截
        let mut longest: HashMap<[char; 4], u32> = HashMap::new();
        for (key, g) in &self.grams {
            let len = key.iter().filter(|c| **c != '\0').count();
            let mut k = *key;
            k[len - 1] = '\0';
            if !NOT_IN_NAMES.contains(key[len - 1]) {
                let n = longest.entry(k).or_default();
                *n = (*n).max(g.count);
            }
        }
        self.grams
            .iter()
            .filter_map(|(key, g)| {
                let len = key.iter().filter(|c| **c != '\0').count();
                let name: String = key[..len].iter().collect();
                let tagged = self.tags.contains_key(&name) && !self.one_too_many(&name);
                let diverse = g.left.len() >= 3.min(g.count as usize)
                    && g.right.len() >= 3.min(g.count as usize);
                if g.count < MIN_MENTIONS || !(diverse || tagged) {
                    return None;
                }
                if key[1..len].iter().any(|c| NOT_IN_NAMES.contains(*c)) && !tagged {
                    return None;
                }
                let head: String = key[..2].iter().collect();
                if COMMON_WORDS.contains(&head.as_str()) && !tagged {
                    return None;
                }
                let part_of_longer = longest.get(key).copied().unwrap_or(0) * 10 >= g.count * 6;
                let short = if len > 2 { shorter(key, len) } else { 0 };
                let extra_char = short > 0 && g.count * 10 < short * 4;
                (tagged || !(part_of_longer || extra_char)).then_some((name, g.count))
            })
            .collect()
    }
}

/// 名字在书里的一处位置：（第几章，第几段，字节位置）。
pub(crate) type Place = (usize, usize, usize);

#[derive(Debug, Clone, Default)]
pub(crate) struct Candidate {
    pub surface: String,
    pub mentions: u32,
    pub chapters: u32,
    pub first: Option<Place>,
    pub first_segment: Option<i64>,
    pub excerpts: Vec<String>,
    last_chapter: Option<usize>,
}

/// 第二遍：取片段。
pub(crate) struct Collector {
    lang: Lang,
    names: Option<AhoCorasick>,
    pub found: Vec<Candidate>,
    /// 两个候选（编号小的在前）挨着出现的位置。
    pub near: HashMap<(usize, usize), Vec<Place>>,
    expected: u32,
}

/// 一次找出全部名字，同一处取最长的。
fn any_of(names: &[String]) -> Option<AhoCorasick> {
    AhoCorasick::builder()
        .match_kind(MatchKind::LeftmostLongest)
        .build(names)
        .ok()
}

impl Collector {
    /// `chapters` 用来把片段分散到全书。
    pub fn new(names: Vec<String>, lang: Lang, chapters: usize) -> Self {
        Self {
            lang,
            names: any_of(&names),
            found: names
                .into_iter()
                .map(|surface| Candidate {
                    surface,
                    ..Default::default()
                })
                .collect(),
            near: HashMap::new(),
            expected: u32::try_from(chapters).unwrap_or(u32::MAX),
        }
    }

    pub fn add(&mut self, chapter: usize, body: &[Paragraph]) {
        let Some(names) = &self.names else { return };
        for (p, para) in body.iter().enumerate() {
            let hits: Vec<(usize, usize, usize)> = names
                .find_iter(&para.text)
                .map(|m| (m.pattern().as_usize(), m.start(), m.end()))
                .filter(|(_, start, end)| whole_word(&para.text, *start, *end))
                .collect();
            for (k, &(i, start, end)) in hits.iter().enumerate() {
                let c = &mut self.found[i];
                c.mentions += 1;
                if c.last_chapter != Some(chapter) {
                    c.last_chapter = Some(chapter);
                    c.chapters += 1;
                }
                if c.first.is_none() {
                    c.first = Some((chapter, p, start));
                    c.first_segment = para
                        .starts
                        .iter()
                        .rev()
                        .find(|(at, _)| *at <= start)
                        .map(|s| s.1);
                }
                // 首次出现、同章再一处，之后每隔四分之一本书取一处
                let due = match c.excerpts.len() {
                    0 | 1 => true,
                    n if n < EXCERPTS => {
                        let step = self.expected as usize * (n - 1) / EXCERPTS;
                        chapter >= step && c.first.is_some_and(|f| f.0 < chapter)
                    }
                    _ => false,
                };
                if due {
                    let text = excerpt(&para.text, start, end, EXCERPT_SIDE);
                    if !c.excerpts.contains(&text) {
                        c.excerpts.push(text);
                    }
                }
                for &(j, next, _) in hits[k + 1..].iter().take(4) {
                    // 字节距离粗算：中文每字 3 字节
                    let limit = if self.lang == Lang::En {
                        NEAR * 2
                    } else {
                        NEAR * 3
                    };
                    if next - end > limit {
                        break;
                    }
                    if i != j {
                        let places = self.near.entry((i.min(j), i.max(j))).or_default();
                        if places.len() < PAIR_PLACES
                            && places.last().is_none_or(|l| (l.0, l.1) != (chapter, p))
                        {
                            places.push((chapter, p, start));
                        }
                    }
                }
            }
        }
    }
}

/// 位置两侧各取 `side` 个字，截断处补省略号。
pub(crate) fn excerpt(text: &str, start: usize, end: usize, side: usize) -> String {
    let from = text[..start]
        .char_indices()
        .rev()
        .nth(side - 1)
        .map_or(0, |(i, _)| i);
    let to = text[end..]
        .char_indices()
        .nth(side)
        .map_or(text.len(), |(i, _)| end + i);
    let mut out = String::new();
    if from > 0 {
        out.push('…');
    }
    out.push_str(text[from..to].trim());
    if to < text.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(text: &str) -> Vec<Sentence> {
        let mut out = Vec::new();
        for (para, line) in text.lines().enumerate() {
            let mut rest = line;
            while !rest.is_empty() {
                let dialogue = rest.starts_with(['“', '"']);
                let end = if dialogue {
                    rest.char_indices()
                        .skip(1)
                        .find(|(_, c)| matches!(c, '”' | '"'))
                        .map_or(rest.len(), |(i, c)| i + c.len_utf8())
                } else {
                    rest.find(['“', '"']).unwrap_or(rest.len())
                };
                let (a, b) = rest.split_at(end);
                out.push((out.len() as i64, para as u32, dialogue, a.to_string()));
                rest = b;
            }
        }
        out
    }

    fn scan(text: &str, lang: Lang, known: &[&str]) -> Vec<String> {
        let mut s = Scanner::new(lang);
        s.add(&paragraphs(&body(text), lang));
        let known: Vec<String> = known.iter().map(|s| s.to_string()).collect();
        s.finish(&known, MAX_CANDIDATES)
    }

    #[test]
    fn finds_untagged_surname_names_and_tagged_nicknames() {
        let names = scan(
            "江勤推开门。\n看见江勤，她笑了。\n于是江勤坐下。\n只有江勤没动。\n\
             大忽悠说：“走。”\n大忽悠说：“快走。”\n少年说：“不。”\n少年说：“不走。”",
            Lang::Zh,
            &[],
        );
        assert!(names.contains(&"江勤".into()), "{names:?}");
        assert!(names.contains(&"大忽悠".into()), "{names:?}");
        assert!(!names.contains(&"少年".into()));
    }

    #[test]
    fn drops_name_plus_particle_and_half_names() {
        let mut text = String::new();
        for tail in [
            "的手", "的脸", "的心", "看着", "转身", "走了", "没有", "站在",
        ] {
            text.push_str(&format!(
                "他看陈伶{tail}一眼。\n陈伶{tail}。\n见陈伶{tail}。\n"
            ));
        }
        for tail in ["推门", "回头", "点头", "愣住", "叹气"] {
            text.push_str(&format!(
                "李秀春{tail}。\n见李秀春{tail}。\n和李秀春{tail}。\n"
            ));
        }
        let names = scan(&text, Lang::Zh, &[]);
        assert!(names.contains(&"陈伶".into()), "{names:?}");
        assert!(names.contains(&"李秀春".into()), "{names:?}");
        for bad in ["陈伶的", "李秀"] {
            assert!(!names.contains(&bad.into()), "{names:?}");
        }
    }

    #[test]
    fn finds_english_names_but_not_sentence_starts() {
        let names = scan(
            "He met Agent 47 there, and Agent 47 saw P5092; then Agent 47 and P5092 left P5092.\n\
             He met Sherlock Holmes there. Then Mrs. Hudson came, and Sherlock Holmes rose.\n\
             After that Sherlock Holmes saw Mrs. Hudson. Suddenly it rained. Suddenly it stopped.\n\
             He told Mrs. Hudson about it. Suddenly he left.",
            Lang::En,
            &[],
        );
        assert!(names.contains(&"Sherlock Holmes".into()), "{names:?}");
        assert!(names.contains(&"Mrs. Hudson".into()), "{names:?}");
        assert!(names.contains(&"Agent 47".into()), "{names:?}");
        assert!(names.contains(&"P5092".into()), "{names:?}");
        assert!(!names.iter().any(|n| n == "Suddenly" || n == "He"));
    }

    #[test]
    fn known_names_are_always_candidates_and_the_list_is_capped() {
        let names = scan("什么都没有。", Lang::Zh, &["白银之王", "少年"]);
        assert_eq!(names, ["白银之王"]);
        let mut s = Scanner::new(Lang::Zh);
        for i in 0..500 {
            s.tags.insert(format!("角色{i}号"), 3);
        }
        let kept = s.finish(&["末角".into()], 400);
        assert_eq!((kept.len(), kept[0].as_str()), (400, "末角"));
    }

    #[test]
    fn collects_first_place_excerpts_and_pairs() {
        let names = vec!["韩蒙".to_string(), "蒙哥".to_string()];
        let mut c = Collector::new(names, Lang::Zh, 8);
        for ch in 0..8 {
            let text = format!("第{ch}天，韩蒙来了。");
            c.add(ch, &paragraphs(&body(&text), Lang::Zh));
        }
        c.add(8, &paragraphs(&body("“蒙哥！”韩蒙回头。"), Lang::Zh));
        let han = &c.found[0];
        assert_eq!((han.mentions, han.chapters), (9, 9));
        assert_eq!(han.first, Some((0, 0, "第0天，".len())));
        assert_eq!(han.first_segment, Some(0));
        assert_eq!(han.excerpts.len(), EXCERPTS);
        assert!(han.excerpts[0].contains("第0天") && han.excerpts[3].contains("第4天"));
        assert_eq!(c.near[&(0, 1)].len(), 1);
    }

    #[test]
    fn excerpt_cuts_on_characters() {
        let text = "一二三四五韩蒙六七八九十";
        let at = text.find("韩蒙").unwrap();
        assert_eq!(excerpt(text, at, at + 6, 2), "…四五韩蒙六七…");
        assert_eq!(excerpt("韩蒙", 0, 6, 2), "韩蒙");
    }
}
