// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Testing
import AWInference

struct ReadbackComparisonTests {
    @Test func detectsSpecificSpansAndKinds() throws {
        let result = ReadbackComparison(spoken: "玉帝今天来了十二次", transcript: "玉弟今来了13次次", properNames: ["玉帝"])
        try #require(result.issues.map(\.kind) == [.substitution, .omission, .substitution, .repetition])
        #expect(result.issues.first?.properName == "玉帝")
        #expect(result.issues.first?.offset == 1)
        #expect(result.issues[1].expected == "天")
        #expect(result.issues[2].number)
        #expect(result.issues.last?.heard == "次")
    }

    @Test func bilingualSentenceBaseline() {
        // 原文、实际送读稿、回听、人工标注。含词典替换、人工覆盖和故意植入的错误。
        let fixtures = [
            ("重庆银行", "虫庆银行", "虫庆银行。", false),
            ("请读单行", "请读单航", "请读单航", false),
            ("第12章", "第十二章", "第１２章", false),
            ("2026年", "二〇二六年", "2026年", false),
            ("Hello, Lydia!", "Hello, Lydia!", "HELLO Lydia", false),
            ("看那棵树", "看那棵树", "看树", true),
            ("明天回家", "明天回家", "明天明天回家", true),
            ("第一场", "第一场", "第二场", true),
            ("A quiet day.", "A quiet day.", "A very quiet day.", true),
            ("Kitty spoke.", "Kitty spoke.", "Lydia spoke.", true),
            ("有人吗", "有人吗", "", true)
        ]
        var falseAlarms = 0, missed = 0
        for (raw, spoken, heard, faulty) in fixtures {
            let comparison = ReadbackComparison(spoken: spoken, transcript: heard, properNames: ["Kitty", "Lydia"])
            let detected = !comparison.issues.isEmpty
            if detected && !faulty { falseAlarms += 1 }
            if !detected && faulty { missed += 1 }
            #expect(detected == faulty, "原文 \(raw)，朗读稿 \(spoken)，回听 \(heard)")
        }
        #expect(falseAlarms == 0)
        #expect(missed == 0)
    }

    @Test func numbersKeepSignsAndDecimalPoints() {
        #expect(ReadbackComparison(spoken: "负三点一四", transcript: "-3.14").issues.isEmpty)
        #expect(ReadbackComparison(spoken: "负三度", transcript: "3度").issues.first?.number == true)
        #expect(ReadbackComparison(spoken: "Chapter twenty-five", transcript: "Chapter 25").issues.isEmpty)
        #expect(ReadbackComparison(spoken: "twelve", transcript: "thirteen").issues.first?.number == true)
    }

    @Test func repeatedAndInsertedWordsAreDifferent() {
        let repeated = ReadbackComparison(spoken: "Kitty, wait.", transcript: "Kitty Kitty wait", properNames: ["Kitty"])
        #expect(repeated.issues.first?.kind == .repetition)
        #expect(repeated.issues.first?.properName == "Kitty")
        let inserted = ReadbackComparison(spoken: "快走", transcript: "快点走")
        #expect(inserted.issues.first?.kind == .insertion)
        #expect(inserted.edits == 1 && inserted.units == 2)
    }
}
