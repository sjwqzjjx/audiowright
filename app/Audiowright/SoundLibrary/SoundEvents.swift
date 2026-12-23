// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 各种声音事件的说法。输入都已转成简体小写并切成小句。
/// 名词（脚步声、雷声）直接算，动词要连着声源（推开门、door swung open）才算。
enum SoundEvents {
    private static let door = "(?:房|大|木|铁|院|车|家|店|庙|寺|山|后|前|正|边|侧|角|柴|石|宫|殿|城|舱|厢|卧室|书房|厨房|病房|办公室|防盗)?(?:门|(?<!心)扉)"
    private static let gap = "[^，。]{0,6}?"
    private static let knocks = "(?:敲|叩|扣|拍|砸|擂|捶|磕|顶了|搡)"
    private static let opened = "(?:推|拉|打|踢|踹|撞|顶|拽|扯|掀|弄|吹|敲|拧|旋|扭|滑|弹|砍|劈)"
    private static let glassware = "(?:玻璃|琉璃|酒杯|高脚杯|水杯|杯子|花瓶|瓶身|烧杯|试管|玻璃杯|瓶子|酒瓶|水瓶|药瓶|镜子|镜|窗玻璃|灯泡|灯罩)"
    private static let shoes = "(?:运动鞋|军靴|布鞋|鞋子|皮鞋|皮靴|靴子|靴|高跟鞋|鞋跟|鞋底|拖鞋|木屐|脚跟)"
    private static let the = #"(?:[\w'-]+ ){0,4}?"#
    private static let few = #"(?:[\w'-]+ ){0,2}?"#
    private static let pane = "(?:glass|window|windowpane|pane|mirror|tumbler|goblet|beaker|vase|test tube|wineglass|bottle|windscreen|windshield|skylight|lamp-?glass)(?:es|s)?"

    private struct Rule {
        let event: String
        /// 声源在前一小句时（门环被人扣住，连响三声），整句里须有它才算。
        var need: SoundPattern?
        let pattern: SoundPattern

        init(_ event: String, need: String? = nil, _ patterns: [String]) {
            self.event = event
            self.need = need.map { SoundPattern($0) }
            pattern = SoundPattern(patterns.joined(separator: "|"))
        }
    }

    private static let rules = [
        Rule("敲门", [
            "\(knocks)(?:了|着|响|起|打|击|得|动)*[^，。走进出到往向开]{0,16}?\(door)(?!砖|外|口|前)",
            "(?:敲|叩|扣|拍|砸|打)门(?:的)?声|打门(?!前|外|里|面|后)",
            "(?:传来|响起|听见|听到|响了)[^，。]{0,10}?(?:叩击|敲击|敲打|叩响)(?!键盘|乐)",
            "\(door)(?:板|环|扇|铃|上|外)?[^，。开关]{0,8}?\(knocks)(?:响|得|了|起|击)",
            "\(door)(?:板|环|扇|上|外)?[^，。开关]{0,6}?(?:传来|响起|响了)[^，。]{0,8}(?:敲|叩|扣|响|声|下)(?!脚步)(?<!脚步声)",
            #"\b(?:knock(?:ed|s|ing)|rapp?(?:ed|s|ing)|tapp?(?:ed|s|ing)|pound(?:ed|s|ing)|bang(?:ed|s|ing)|hammer(?:ed|s|ing)|thump(?:ed|s|ing)|beat(?:ing)?) \#(few)(?:at|on|upon|against) \#(the)(?:door|gate|doorframe|hatch|shutter)s?\b"#,
            #"\bknock(?:ed|s)(?: (?:\w+ly|twice|once|again|thrice|hard|loud|\w+ times))*\s*$"#,
            #"\b(?:a|an|another|the|her|that|this|\w+ing|loud|sharp|gentle|soft|low|heavy|double|two|three|four|several|resolute|timid) (?:(?!could|can|would|to|will|did|should|might|must|never|not)[\w'-]+ ){0,2}?(?:knocks?|knocking|raps?|rapping)\b(?! (?:over|down|out|about|him|her|it|them|me|his|my|off))"#,
            #"\bknock(?:s|ing)? (?:[\w-]+ )?(?:at|on|upon|came|sounded|echoed|for ad\w+)\b"#,
            #"\b(?:tap|taps|tapping|blows|pounding|hammering|banging) (?:at|on|upon) \#(the)door\b|\b(?:thumps?|knocks?|blows?|raps?|bangs?|pounding) (?:shook|rattled|on|at|against|sounded|landed) \#(few)(?:door|gate|hatch)\b|\b(?:knuckles|fists?) (?:[\w-]+ )?(?:tapped|rapped|knocked|pounded|hammered|beat)\b"#
        ]),
        Rule("敲门", need: "门", [
            "(?:敲|叩|扣)(?:了|响了?)?[^，。]{0,3}?(?:[一两二三四五六几]+[下声]|个不停)|(?:叩|敲)击|(?:一下|笃|咚)[^，。]{0,6}?(?:磕|敲|叩)着|拍得[^，。]{0,4}?响|咚咚(?:咚|两声|几声|直?响)"
        ]),
        Rule("敲门", need: #"\bdoor\b"#, [#"\b(?:raps?|knocks?|taps|thumps|blows) (?:sounded|came|followed|echoed|fell)\b"#]),
        Rule("开门", [
            "\(opened)(?:开|开了)[^，。]{0,10}?\(door)(?!闩|锁|缝|外|口|前|帘|栓)",
            "(?:推|破|拉|撞|踹|夺|开)(?:了)?\(door)(?:而)?(?:入|进|出|走|便|就|跑|冲)",
            "(?:把|将)[^，。]{0,8}?\(door)[^，。]{0,4}?开",
            "(?<!离|避|展|公|召|盛|新|不|没|分)开(?:了)?\(door)(?!闩|锁|缝|外|口|前|首|帘|见|红|营|大吉|的(?:人|钥匙|声))",
            "启(?:了)?\(door)|\(door)[^，。的]{0,14}?(?:退|荡|敞|洞|弹|移|旋|裂)开(?!着)",
            "\(door)[^，。的]{0,10}?(?:\(opened)开|开了|而开|自开|齐开|开启|缓缓开|一声开)(?!着)",
            "(?:大|偷|急|忙|密|喝|放|赚|唤|就|便)开[^，。]{0,3}?\(door)(?!闩|锁|缝|外|口|首|帘)",
            "(?:拧|旋|扭|转)(?:开|动)(?:了)?[^，。]{0,4}?(?:把手|门把|门锁|门钮)|开门(?:的)?声",
            #"\b(?:open(?:ed|s|ing)|unlatched|unbolted|unlocked) (?!of)\#(the)(?<!its )(?:door|gate)s?\b(?!way|step)"#,
            #"\b(?:push|pull|kick|swing|swung|thr[eo]w|flung|fling|wrench|shov|thrust|burst|tore|slid|dr[ea]w|forc|yank|jerk|nudg|eas|haul|shoulder)(?:ed|s|e|ing|d)? (?:open \#(the)(?:door|gate)s?|\#(the)(?:door|gate)s? (?:\w+ )?(?:open|wide|back|inward|outward|ajar))\b"#,
            #"\b(?<!the open )(?:door|gate)s? (?:(?!was|shall|will|would|be|stood|is|were|left|remained|half|lay|to)[\w'-]+ ){0,3}?(?:opened|opens|open|inward|outward|aside|gave way)\b"#,
            #"\b(?:door|gate)s? (?:was|were|is|had been) \#(few)(?:opened|(?:thrown|flung|pushed|pulled|torn|burst|swung) open)\b"#
        ]),
        Rule("开门", need: "门", ["推开(?:了)?(?:进|走|一条|一道)|自开$"]),
        Rule("开门", need: #"\b(?:door|gate|hatch|portal)\b"#, [
            #"\b(?:opened|unlocked|unlatched) it\b|\b(?:door|gate|hatch|portal)s? (?:\w+ )?(?:parted|yielded|gave|slid|creaked open|groaned open|wide)\b(?! (?:shut|to|closed))"#
        ]),
        Rule("关门", [
            "(?:关|掩|合|带|阖|闭|锁|摔|甩|碰|撞)(?:上|了|好|紧|拢|住)+[^，。]{0,8}?\(door)(?!外|口|前|帘)",
            "(?:把|将)[^，。]{0,8}?\(door)[^，。]{0,5}?(?:关|掩|合|阖|带上|摔|闭|锁|甩)",
            "(?:关|掩|闭|摔)\(door)(?!外|口|前|弟子|大吉|放|的(?:人|时间))",
            "\(door)[^，。的]{0,14}?(?:落了?锁|闭合|撞上|撞了?上|砰地?关|合拢|合严|合了?起)|(?:阖|掩|闩)(?:上|了)?\(door)(?!外|口|前)",
            "\(door)[^，。的]{0,10}?(?:关上|关了|合上|合拢|关闭|掩上|阖上|闭上|带上|摔上|锁上|关紧|关死)|关门(?:的)?声",
            #"\b(?:shut|shuts|shutting|clos(?:ed(?! (?:door|gate)s?\b)|es|ing)|slamm?(?:ed|s|ing)|bang(?:ed|s)|bolt(?:ed|s)) (?!of)\#(the)(?<!its )(?:door|gate)s?\b"#,
            #"\b(?:door|gate)s? (?:(?!was|is|were|half|to|remained|stayed|stubbornly|stood)[\w'-]+ ){0,3}?(?:slammed|shut|closed|banged|clanged|thudded|boomed|crashed)\b(?! (?:open|back|inward|on its|against))"#,
            #"\b(?:door|gate)s? (?:was|were) \#(few)(?:slammed|banged|shut behind|closed behind)\b|\b(?:latch|lock|bolt) (?:\w+ )?(?:snapp|click|clunk|thudd|shot|slid)\w* (?:home|shut|behind|into place)\b"#,
            #"\b(?:pull|push|swing|swung|dr[ea]w|bang|kick)(?:ed|s|ing)? \#(the)(?:door|gate) (?:to|shut|closed)\b"#
        ]),
        Rule("玻璃", [
            "\(glassware)[^，。]{0,10}?(?:碎了|碎裂|破碎|粉碎|炸裂|炸开|震碎|打碎|砸碎|撞碎|四溅|迸裂|碎成|碎一地|碎开|崩裂|崩碎|稀碎|裂开|裂成|爆裂|碎响|爆开)",
            "(?:打|砸|撞|震|击|敲|摔|碰|踢|踩|捏)(?:碎|破)[^，。]{0,8}?(?:\(glassware)|窗)|\(glassware)(?:破碎|碎裂|碎)的?声|碎玻璃[^，。]{0,4}?(?:落|溅|飞|洒|撒|哗)",
            #"\b\#(pane) \#(few)(?:shattered|smashed|broke|splintered|exploded|burst|cracked across|(?:went|flew|fell|crashed|broke) \#(few)(?:to|into|in) (?:pieces|bits|fragments|shards|smithereens))\b"#,
            #"\b(?:shattered|smashed|broke|splintered) \#(the)\#(pane)\b"#,
            #"\b(?:crash|tinkle|sound|shatter|smash|shiver|clatter|splinters|shards|shower|jingle|jangle|splintering|crunch)(?:ing)? of \#(the)glass\b|\b(?:falling|flying|breaking|splintering|shattering) glass\b"#,
            #"\b(?:came|went|crashed|flew|smashed|burst|crash) (?:\w+ )?(?:through|at|into) \#(the)(?:window|windowpane|glass|pane|windscreen|skylight)\b"#
        ]),
        Rule("玻璃", need: glassware, [
            "(?:碎片|碎碴子?|碎渣子?|玻璃碴子?|玻璃渣)[^，。]{0,6}?(?:溅|四处|四散|四溅|飞|落|撒|散|洒|蹦|崩)|(?:摔|砸|跌|碎)[^，。]{0,3}?(?:粉碎|稀碎|成[^，。]{0,3}?(?:片|块|瓣)|了?一地)|应声而碎"
        ]),
        Rule("玻璃", need: #"\b\#(pane)\b"#, [
            #"\b(?:burst across|shattered|splintered|smashed (?:on|to|against|into)|(?:went|flew|broke) (?:to|into) (?:pieces|bits)|\\w* ?shards|into a (?:thousand|hundred|million) \w+|broken glass was)\b"#
        ]),
        Rule("雨声", [
            "下(?:起|着|了|开|的是)*[^，。]{0,5}?雨(?!伞|衣|鞋|夜|季|天|水|棚|点子?大的)",
            "(?:落|飘|淋|降|洒)(?:起|着|了|下)*[^，。]{0,3}?雨(?!伞|衣|鞋|夜|季|天|水|棚)",
            "雨(?:点|水|丝|珠|势|声|幕|滴|线|脚)?(?:子)?[^，。伞衣鞋]{0,6}?(?:下得|下着|下到|下个|落|倾盆|倾泻|敲|打|拍|砸|冲刷|刷|浇|泼|抽|哗|淅沥|淅淅沥沥|滂沱|瓢泼|如注|如倾|越下|越来越|渐大|渐密|噼|劈|潺潺|不停|未停|还在|又大|来了|大作|绵绵|骤|飘|潲|更大|更急|愈|顺着|斜|织|模糊|裹)",
            "淅沥|淅淅沥沥|(?:忽|骤|天)雨$|(?:细|小|骤|夜|秋|春|冷|急)雨[^，。]{0,4}?(?:沙沙|簌簌|渐|正|仍)",
            "雨声|(?:听|闻|传来|响起)[^，。]{0,6}?雨", "(?:大|暴|骤|阵|急)雨$|(?:大|暴|骤)雨(?:倾|突|骤|忽|冲|如(?:注|泼|倾|瓢)|里|中)",
            "(?:冒|顶|淋|踏)着[^，。]{0,3}?雨|(?:在|进|入|过|站|跑|走)[^，。]{0,4}?雨(?:里|中|幕)|(?:窗外|外面|屋外|外头|门外|院外|车外)[^，。]{0,4}?雨(?!伞|衣|鞋|棚|停|具)",
            #"\brain(?:drops)? (?:(?!coat|water)[\w'-]+ ){0,3}?(?:fell|falling|poured|pouring|patter\w*|drumm\w*|beat|beating|lash\w*|came|coming|hammer\w*|stream\w*|pelt\w*|dripp\w*|splash\w*|started|began|hiss\w*|swept|drove|driving|rattl\w*|continued|increased|slant\w*|spatter\w*|struck|tapp\w*|ran down|sluic\w*|had not let up)\b"#,
            #"\bit (?:(?:was|is) \#(few)(?:raining|pouring|drizzling|coming down (?:hard|in)|bucketing)|(?:began|started|begins|had begun) to (?:rain|drizzle|pour)|(?:was|is) (?:beginning|starting) to (?:rain|drizzle|pour)|rained|poured|drizzled)\b"#,
            #"\b(?:sound|patter|drumming|beating|splash|hiss|roar|noise|drip|pattering|rush|lash|lashing|tapping|rattle|whisper|murmur|gust|burst|curtain|sheets|torrents) of \#(few)(?:rain|water from the gutters)\b|\b(?:downpour|cloudburst|deluge)\b|\bdrizzle (?:\w+ )?(?:patter|fell|fall|tapp|hiss|began|started|drift)\w*|\bwind and (?:the )?rain (?!coat)\w+"#,
            #"\b(?:through|in|into|against|out in) the (?:\w+ )?rain\b(?!coat)|\b(?:drops|raindrops) (?:[\w'-]+ ){0,3}?(?:smack|patter|drum|spatter|splash|splatter|plop)\w*"#
        ]),
        Rule("脚步", [
            "(?:脚步|足音|步履|脚|步)(?:的)?(?:儿)?(?:声|响)",
            "趿拉|拖着(?:脚步|步子)|(?:迈着|放重|加快)[^，。]{0,6}?(?:脚步|步子)|踏着[^，。]{0,10}?(?:跑|走|奔)[^，。]{0,3}?(?:来|去|过|近)|步子[^，。]{0,6}?(?:靠近|走近|逼近|咚|噔)",
            "(?:听|闻|传来|响起|响着)[^，。]{0,10}?(?:脚步|足音)",
            "脚步[^，。声响]{0,6}?(?:由远|渐近|渐远|越来越近|越来越响|咚|噔|嗒|哒|踏在|踩在|杂沓|纷沓)",
            "\(shoes)[^，。]{0,8}?(?:踩|踏|敲|磕|咯|哒|嗒|叩|响|声|笃|橐)|(?:楼梯|楼板|地板|木板)[^，。]{0,8}?(?:咚咚|噔噔|蹬蹬|咯吱|吱嘎|吱呀)|脚下[^，。]{0,6}?(?:咯吱|沙沙|嘎吱|吱嘎)",
            "(?:咚咚|噔噔|蹬蹬|笃笃|哒哒|嗒嗒|橐橐)(?:咚|噔|蹬)?(?:地)?[^，。]{0,3}?(?:上|下|跑|走)(?:了)?(?:楼|来|去|过)",
            #"\b(?<!upon the )(?<!in the )(?:footsteps?|footfalls?|foot-steps?)\b(?! (?:marked|of (?:our|his|her|my|the)|in the (?:snow|dust|sand|mud)|prints))"#,
            #"\b(?:steps|step) (?:\w+ )?(?:approach|sound|echo|came|on the|upon the|in the (?:hall|passage|corridor)|outside|behind|ascend|descend)\w*|\b(?:sound|tread|tramp|patter|shuffl\w*|scuff|thud|clank|click|clack|clump|stamp|pounding|crunch|echo|pad|padding|tap|fall|clatter|scuffle) of (?:[\w'-]+ ){0,4}?(?:feet|steps|boots|shoes|heels)\b"#,
            #"\b(?:boots?|heels?|shoes|trainers|sneakers|loafers|brogues|feet|slippers|sandals|hobnails) (?:[\w'-]+ ){0,2}?(?:clump|squeak|clang|slap|pad|hammer|scrap|click|tapp|thud|pound|clatter|crunch|echo|tramp|padd|shuffl|tread|scuff|slapp|clack|clopp|creak|thump|drumm|rang|ringing|clomp)\w*\b"#,
            #"\b(?:slow|heavy|light|soft|steady|firm|measured|quick|his|her|their|someone's|somebody's|our|a) (?:\w+ )?tread\b(?! (?:the|water))|\b(?:boards?|floorboards?|stairs?|staircase|planks?) (?:\w+ ){0,3}?(?:creaked|groaned|squeaked) (?:\w+ )?(?:under|beneath|as|with every)\b|\b(?:was|were|kept) pacing\b"#
        ]),
        Rule("雷声", [
            "天雷[^，。]{0,10}?(?:轰|劈|砸|落)|(?:闪电|电蛇|电光)[^，。]{0,3}?(?:劈|击)(?:中|在|开|断)",
            "雷(?:的)?(?:声|鸣|响)|雷[^，。达管区锋同横]{0,3}?(?:打在|劈|炸|轰|滚|响)", "(?:打|响|炸|滚|劈)(?:了|着|过|起|开|出|下|来)*[^，。]{0,5}?(?:雷|霹雳)(?!达|管|区|锋|同|横)",
            "(?:一声|一个|一道|一记|阵阵|几声|声声|滚滚|隆隆)[^，。]{0,4}?(?:惊雷|炸雷|闷雷|响雷|焦雷|雷|霹雳)(?!达|管|区|锋|同|横)",
            #"\bthunder(?:clouds)? (?:(?!storm)[\w'-]+ ){0,2}?(?:roll|rumbl|crack|boom|growl|crash|broke|roar|sound|peal|burst|mutter|shook|echo|clap|came|follow|began|grumbl|answer)\w*"#,
            #"\b(?:clap|peal|crash|roll|rumble|crack|roar|boom|growl|burst|sound|noise|bolt|grumble|mutter\w*|rumbl\w+|roll\w+|grumbl\w+)s? of (?:[\w'-]+ ){0,2}?thunder\b"#,
            #"\bit (?:thundered|was thundering|began to thunder)\b|\bthunderclaps?\b|\bpeal (?:split|shook|rolled|rattled|broke)\b|^(?:(?:and|the) )?thunder$"#
        ]),
        Rule("雷声", need: "天边|天际|云|闪电|天上|天空|暴雨|雷", ["轰隆|隆隆|轰鸣着滚"]),
        Rule("雷声", need: #"\b(?:sky|storm|clouds?|lightning|horizon|thunder\w*)\b"#, [#"\b(?:rumbled|rumbling|rumble|boomed|growled overhead)\b"#]),
        Rule("紧张", [#"气氛[^，。]{0,4}?(?:紧张|凝重|突变|凝固)|(?:陡然|骤然)紧张|\b(?:tension|unease) (?:\w+ )?(?:rose|mounted|grew|tightened)\b"#]),
        Rule("舒缓", [#"如释重负|(?:终于|总算|长长地?)[^，。]{0,3}?松了?一?口气|\btension (?:melted|eased|drained)\b|\bsighed with relief\b"#])
    ]

    /// 事件按出现位置排序，同一事件一个小句只报一次。
    static func find(in clause: String, sentence: String) -> [(String, Range<String.Index>)] {
        var first: [String: Range<String.Index>] = [:]
        for rule in rules where rule.need?.matches(sentence) != false {
            guard let range = rule.pattern.first(in: clause) else { continue }
            if let old = first[rule.event], old.lowerBound <= range.lowerBound { continue }
            first[rule.event] = range
        }
        return first.map { ($0.key, $0.value) }.sorted { ($0.1.lowerBound, $0.0) < ($1.1.lowerBound, $1.0) }
    }
}
