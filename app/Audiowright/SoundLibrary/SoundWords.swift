// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 识别用的词表。输入都已转成简体小写。规则偏保守：拿不准就不建议。
enum SoundWords {
    // MARK: - 先遮掉的词

    /// 含有“别、没、不、说、像、要、想、会”等字却不表示否定、转述或假设，以及含事件字样的惯用语。
    static let harmless = SoundPattern([
        "《[^》]*》",
        "特别|别人|别处|别墅|别院|别的|别致|别样|别是|区别|分别|个别|级别|性别|差别|辨别|[告离道送作拜惜话永]别",
        "没[^，。]{1,4}过[^，。]{0,3}的|没过?多久|没多[久时]|没一?会儿|没几[^，。]{0,3}|不一?会儿?|不多[时久会]|不久|过不多时|不大工夫|不到[^，。]{0,4}?(?:工夫|时间|分钟|刻)",
        "不由得?|不禁|不觉|不料|不想便|不期|不住地?|忍不住|禁不住|止不住|按捺不住|不停地?|不断地?|不慌不忙|毫不[^，。]{2,3}|不假思索|迫不及待|二话不说|二话没说|不约而同|不紧不慢|不动声色|不声不响|不分青红皂白|不管三七二十一|不耐烦地?|不顾[^，。]{0,6}|不但|不仅|不只|不光|不得不|不知何时|不知什么时候|不知从哪儿?|冷不防|冷不丁|好不容易|没好气地?|不安地?",
        "(?:一言|一声)不[发吭]地?|悄无声息地?|无声无息地?|无声地?|无奈地?|没精打采地?|没命地?|有气无力地?|莫名|莫非",
        "说完话?|说罢|说毕|说着话?|说了?[^，。]{0,3}?声|说到这里|说话间|说时迟|说笑着?|边说边|小说|据说书|听说书[^，。]{0,3}|说书[^，。]{0,3}|道别|知道|街道|过道|隧道|轨道|味道",
        "没想到|想必|理想|[画录图石雕佛肖神塑偶影铜摄蜡群]像|头像|好像是(?=[^，。]*?声)",
        "部门|专门|热门|冷门|澳门|厦门|掌门|师门|名门|豪门|寒门|登门|出门|(?<![关合掩带闭锁摔])上门|串门|满门|油门|门派|门生|门徒|门第|门类|窍门",
        "重要|主要|要紧|要么|需要|次要|险要|机会|聚会|会议|会儿|会客|会场|会馆|宴会|社会|理会|大会|能干|才能|能听[见到得]?|可以?听[见到得]|能够听[见到]",
        "(?<!假|譬)如此|如期|如约|如常|如故|如实|如愿|如数|如果然|何必|未央|未几|姓[别莫]|哪怕|恐怕是",
        "准备好[^，。]{0,3}|希望工程|等等|等级|平等|高等|头等|每[一]?(?:步|下|声|字|个字)",
        "开门见山|开门红|开门大吉|开门七件事|开门揖盗|闭门(?!声)|鬼门关|滚木雷石|如雨(?!下得)|关门弟子|关门大吉|关门打狗|敲门砖|打雷下雨地?喊|雷声大.{0,2}?雨点小|雷厉风行|雷打不动|暴跳如雷|如雷贯耳|掌声雷动|欢声雷动|鼾声如雷|满城风雨|风里来.?雨里去|风雨[同无]\\w|枪林弹雨|腥风血雨|挥汗如雨|泪如雨下|泪下如雨|汗如雨下|栉风沐雨|和风细雨|雨后春笋|雨过天[晴青]|打破(?:了)?[^，。]{0,4}?(?:沉默|僵局|寂静|宁静|平静|纪录|安静)",
        #"\bnot long after\b|\bno sooner\b|\bbefore long\b|\bno doubt\b|\bnothing but\b|\bnot only\b|\bif only\b(?= \w+ly)|\bnone the less\b|\bnevertheless\b|\bnotwithstanding\b|\bwithout (?:a word|another word|waiting|hesitation|hesitating|looking|speaking|turning|further \w+|warning|ceremony|noise|delay|pausing|answering|replying)\b|\bsaid (?:goodbye|good-bye|goodnight|good night|nothing|farewell|no more|so)\b|\bwill (?:of|to live)\b|\bcould (?:\w+ )?(?:hear|make out)\b|\bcan (?:\w+ )?hear\b|\bto my \w+\b|\blike lightning\b|\bat once\b"#,
        #"\bwas no longer\b(?= alone)|\bfoot-?steps? of (?:his|her|their|the) (?:father|master|predecessor|ancestor)s?\b|\bin (?:\w+(?:'s)? ){0,3}?(?:footsteps|steps)\b|\bstolen thunder\b|\bby thunder\b|\bblood and thunder\b"#
    ].joined(separator: "|"))

    // MARK: - 小句内的排除

    /// 否定之后又转折（没说话就推开门），不再受前面的否定管。
    private static let turn = SoundPattern("(?:却|但|可是|而是|反而|反倒|就|便|于是|然后|随即|径直|径自|直接|当即|立刻|立即|终于|又|才|地)(?!是)[^不没未无别莫勿忘]*$")

    private static let negation = SoundPattern(#"不|没|未|无人|无须|无需|别|莫|勿|休想|休要|禁止|严禁|拒绝|忘|懒得|停止|停下|免得|以免|以防|省得|避免|阻止|拦住|制止|放弃|来不及|舍不得|顾不[上得]|难以|谁也|从来\b|n't\b|\b(?:not|never|nobody|no one|none|nothing|neither|nor|without|cannot|unable|hardly|scarcely|barely|instead of|no|cease[ds]?|stopp?(?:ed|s)?|refus\w+|forg[eo]t\w*|fail\w*|declin\w+|neglect\w*|avoid\w*|prevent\w*|forbid\w*|forbade|too \w+ to|before (?!(?:i|he|she|we|they) heard)(?:he|she|they|i|we|it|you|any\w*)|before the \w+(?: could| had)?(?=\s*$))\b"#)

    private static let rest: [(String, SoundPattern)] = [
        // 险些发生的没有发生；祈使句和对“你”说的话是要求，不是叙述。
        ("否定或禁止", SoundPattern(#"差点儿?|差一点|险些|\b(?:nearly|almost)\s*$"#)),
        ("尚未发生", SoundPattern(#"^(?:你们?|您|诸位|各位)(?!的)|^(?:快|赶快|赶紧|千万|务必|记得)(?=[^，。]{0,3}?$)|^(?:please|go and|come and|just|kindly)\s*$|\byou (?:must|have to|had better)\b"#)),
        // 等着听、留神听：声音还没来。
        ("尚未发生", SoundPattern(#"(?:留意|留神|提防|静候|等候|守候|竖起耳朵听)[^，。]{0,4}$|\b(?:listen\w*|wait\w*|strain\w*|watch\w*|look\w*|brac\w+|ache\w*|long\w*|pray\w*|hop\w+) (?:\w+ )?(?:for|to hear|to catch)(?: [\w'-]+){0,3}\s*$"#)),
        ("想象或假设", SoundPattern(#"如果|假如|假使|倘若|倘或|若是|纵(?:有|然|使|是|令)|若(?!干|无其事)|要是|万一|一旦|即使|即便|就算|哪怕|除非|只要|想象|想像|幻想|梦|仿佛|好像|好似|似乎|宛若|以为|可能|也许|或许|大概|恐怕|怕|担心|假装|装作|是否|有没有|会不会|\b(?:if|unless|whether|suppos\w+|imagin(?:e|ed|es|ing)|dream\w* (?:of|that|he|she|i|they)|in (?:a|his|her|my|the) dreams?|pretend\w*|fear\w*|afraid|perhaps|maybe|possibly|might|may|must have|thought|fanc(?:y|ied)|seemed|wish\w*|as though)\b"#)),
        ("比喻", SoundPattern(#"像|如同|犹如|有如|恰如|好比|一如|譬如|比作|是(?=[^，。]{0,2}一[个声记道]$)|如(?=雷|雨|同)|\blike\b|\bas (?:loud|soft|heavy|light|steady) as\b|\bmetaphor\w*"#)),
        ("尚未发生", SoundPattern(#"想|要|令|打算|准备|正欲|意欲|欲|即将|将要|行将|试图|企图|希望|盼|等(?!到)|期待|待会|请|让|叫(?!了|着|声)|命(?!运)|吩咐|示意|催|求|劝|应该|应当|必须|可以|能|会(?!意)|敢|肯|愿|预报|看样子|眼看|明天|明日|改日|改天|下次|以后|今晚|该|(?:去|来)(?=给[^，。]{1,4}开|替[^，。]{1,4}开)|\b(?:will|would|shall|should|could|can|may|must|ought|going to|about to|ready to|wants?|wanted|hop(?:e|ed|ing)|intend\w*|plan\w*|tr(?:y|ied|ying)|expect\w*|wait\w*|tomorrow|soon to|threaten\w*|attempt\w*|order\w*|ask\w*|told|tell|bade|beg\w*|let|let's|prepar\w+|need\w*|in order to|to(?: \w+)?(?=\s*$))(?:\b|$)"#)),
        ("转述", SoundPattern(#"听说|据说|传说|传闻|据称|告诉|提到|谈到|讲到|说|写道|写着|唱道|报告|声称|\b(?:said(?! as)|says|saying|tells|reported|according|heard that|mention\w*|describ\w+|explain\w*|declar\w+|assur\w+|read(?:s|ing)?|wrote|writes|claim\w*)\b"#)),
        ("回忆", SoundPattern(#"回忆|想起|忆起|记得|记起|记忆|往事|\b(?:remember\w*|recall\w*|recollect\w*|memor\w+|reminisc\w+)\b"#)),
        ("过去", SoundPattern(#"\#(past)|\bhad(?: (?!just|begun|started)\w+){0,2}\s*$|\b(?:had been|used to)\b"#)),
        ("习惯", SoundPattern(habit))
    ]

    private static let past = #"昨[天日晚夜]|前[天晚夜]|去年|前年|当年|那年|早年|往年|小时候|儿时|童年|幼时|从前|以前|曾经|曾|往日|昔日|上(?:周|个?月|一?回|一?次)|[一二三四五六七八九十几两多数百千\d]+[天日年月周]个?月?[之以]?前|\b(?:yesterday|last (?:night|week|month|year|time|spring|summer|autumn|winter|\w+day)|(?:years?|days?|weeks?|months?|ages|hours) (?:ago|before|earlier)|once upon|long ago|in (?:his|her|my|their) (?:youth|childhood)|as a (?:boy|girl|child)|formerly)\b"#
    private static let habit = #"每(?!人)|总(?!算|归|之)|常常|经常|时常|往往|平日|平时|素来|一向|向来|历来|从来|永远|始终|随时|照例|照旧|按例|惯例|依例|一到|逢|几乎天天|天天|日日|年年|夜夜|\b(?:always|often|usually|every|sometimes|whenever|generally|frequently|seldom|rarely|habitually)\b"#

    /// 事件之后的词也能取消它：“雷声似的、雨声停了、敲过门”。
    private static let after: [(String, SoundPattern)] = [
        // 以声音为条件或信号：听到三声敲门才可以……
        ("想象或假设", SoundPattern(#"^[^，。]{0,8}?(?:才|方|就|便)(?:可以?|能|准|许|算)|^[^，。]{0,3}?(?:为号|为信号|为准|就是(?:信号|暗号)|的(?:时候|话)[就便才])"#)),
        ("比喻", SoundPattern(#"^[^，。]{0,4}?(?:似的|一样|一般|般)"#)),
        ("否定或禁止", SoundPattern(#"^[^，。]{0,4}?(?:停了|停歇|停住|歇了|住了|止住|渐止|消失|停止|没了|[也都]没|戛然而止|不见了|不响)|^ ?(?:\w+ ){0,2}?(?:stopped|ceased|died away|had stopped)\b"#)),
        ("过去", SoundPattern(#"^过(?!去|来|了|后)"#)),
        ("惯用语", SoundPattern(#"^(?: wide| ajar| behind which| through which)|^(?:营业|做生意|迎客|接客|时间|处|费|钥匙|权)"#))
    ]

    /// 事件本身的字面就不是现场声音：“敲过门、八点关门、不开门”。
    private static let inside: [(String, SoundPattern)] = [
        ("否定或禁止", SoundPattern("(?:听|闻|见|看|觉)不|不[闻见]|没[听有]|没了")),
        ("习惯", SoundPattern(#"永远|始终|随时|[便就才将总都也又]会|\b(?:is|are) (?:\w+ )?(?:shut|closed|opened|locked)\b"#)),
        ("比喻", SoundPattern(#"门(?:永远|始终|一直|随时|也|都|总)*(?:向|对|为|朝)[^，。]{1,12}?(?:敞|打|洞)?开|(?:成功|未来|世界|市场|知识|财富|命运|时代|机遇|机会|希望|艺术|科学|文学|职场|梦想|胜利|幸福|地狱|天堂|智慧|心灵|合作|贸易|谈判|外交|国家|国)(?:的|之)?大?门"#)),
        ("过去", SoundPattern("^(?:敲|叩|开|关|推|下|打)过")),
        ("比喻", SoundPattern("像|好似|如同|如(?!注|泼|倾)|似的")),
        ("否定或禁止", SoundPattern("不[开关动停上]|没[开关]|未[开关]"))
    ]

    private static let trading = SoundPattern("年初|月初|年底|早早|(?:店|铺|馆|超市|商场|银行|摊|食堂|图书馆|[点半]钟?|诊所)[^，。]{0,5}?$")

    /// 门本来就开着：held the door open、with the door open。
    private static let held = SoundPattern(#"\b(?:h[eo]ld(?:s|ing)?|le(?:ave|aves|aving|ft)|with|ke(?:ep|eps|pt|eping)|found|finding|saw|see|set|stood|that|which)\b(?: \w+){0,3}\s*$"#)

    /// 抽象的门：open the door to trade。后面跟人称、冠词或动词的才是真的门。
    private static let abstractDoor = SoundPattern(#"^ (?:to|for|on) (?!(?:a|an|the|his|her|him|them|me|us|my|your|their|our|its|let|see|find|get|look|admit|go|leave|no|one|show|reveal|check|take|call|peer|make|\w+ing|mr|mrs|miss|dr|both|each|two|three|answer|meet|greet|welcome|receive|allow|give|say|tell|announce|ask|inquire|enquire|find|discover|bring|fetch|stare|be)\b)[a-z]+\b"#)
    private static let openedDoor = SoundPattern(#"\b(?:open|clos|shut)\w* [^，。]*\b(?:door|gate)s?\b"#)

    static func block(lead: String, event: String, tail: String) -> String? {
        if openedDoor.matches(event), abstractDoor.matches(tail) { return "比喻" }
        if let match = inside.first(where: { $0.1.matches(event) }) { return match.0 }
        if let match = after.first(where: { $0.1.matches(tail) }), match.0 != "过去" || event.hasSuffix("门") || event.hasSuffix("雨") {
            return match.0
        }
        if ["开门", "关门", "开了门", "关了门"].contains(event), trading.matches(lead) { return "惯用语" }
        if event.hasSuffix("open"), held.matches(lead) { return "惯用语" }
        // 太远的词多半修饰别的动作。
        let near = String(lead.suffix(lead.unicodeScalars.contains { $0.value > 0x2E80 } ? 14 : 60))
        if negation.matches(near), !turn.matches(near) { return "否定或禁止" }
        return rest.first { $0.1.matches($0.0 == "尚未发生" ? near : lead) }?.0
    }

    // MARK: - 跨小句延续

    static let resets = SoundPattern(#"这时|此时|此刻|忽然|突然|忽|猛然|蓦地|骤然|如今|眼下|今天|今日|今晚|现在|正说着|话音|\b(?:now|suddenly|just then|at that moment|today|tonight|as the|this time|all at once)\b"#)

    private static let carried: [(String, SoundPattern)] = [
        ("过去", SoundPattern(past)),
        ("习惯", SoundPattern(habit)),
        ("想象或假设", SoundPattern(#"如果|假如|假使|倘若|倘或|若是|^纵(?:有|然|使|是|令)|^若|要是|万一|即使|即便|除非|梦见|梦到|梦里|梦中|想象|幻想|仿佛|\b(?:if|unless|suppose|imagin(?:e|ed|es|ing)|dream\w* (?:of|that|he|she|i|they)|in (?:a|his|her|my|the) dreams?|as though)\b"#)),
        ("回忆", SoundPattern(#"(?:回忆|想起|忆起|记得|记起)[^，。]{0,4}$|回忆[里中]|\b(?:remember\w*|recall\w*)\b"#)),
        ("想象或假设", SoundPattern(#"说好|约好|约定|讲好|讲明|规定|规矩|暗号|只有|\b(?:agreed|arranged|the rule|the signal)\b"#)),
        ("转述", SoundPattern(#"(?:听说|据说|传说|传闻|告诉[^，。]{0,4}|说|写道|写着)$|预报|\b(?:said|says|told \w+|reported|wrote|according to .*)$"#)),
        ("尚未发生", SoundPattern(#"明天|明日|改天|下次|\btomorrow\b"#))
    ]

    static func carry(_ clause: String) -> String? { carried.first { $0.1.matches(clause) }?.0 }
}
