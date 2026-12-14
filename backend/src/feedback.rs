//! The model may mix notes about a missing answer key into the explanation
//! for a student. Keep these sentences available to the teacher, separately.
use crate::domain::{KeyCheck, Question};

pub fn missing(text: &str) -> bool {
    [
        "未录入答案",
        "答案未录入",
        "未提供参考答案",
        "未提供答案",
        "答案未提供",
        "参考答案为空",
        "答案缺失",
        "缺少参考答案",
        "参考答案缺少",
        "答案未给出",
        "没有给出答案",
    ]
    .iter()
    .any(|m| text.contains(m))
}

fn editorial(sentence: &str) -> bool {
    missing(sentence)
        || ((sentence.contains("教师") || sentence.contains("老师"))
            && sentence.contains("答案")
            && ["核实", "核对", "确认", "补录", "补充", "校对"]
                .iter()
                .any(|word| sentence.contains(word)))
        || [
            "请教师",
            "需教师",
            "由教师",
            "待教师",
            "建议教师",
            "教师核对",
            "教师确认",
            "教师自行",
            "教师补充",
            "教师确定",
            "教师核实",
            "教师裁定",
            "请老师",
            "需老师",
            "由老师",
            "待老师",
            "老师核对",
            "老师确认",
            "建议核对原卷",
            "建议核对原题",
            "建议答案",
        ]
        .iter()
        .any(|m| sentence.contains(m))
}

/// Only run on unconfirmed objective drafts. Neither subjective marking
/// instructions nor teacher-confirmed comments should be reformatted.
pub fn separate(items: &mut [Question]) {
    for q in items {
        if q.written() || !q.uncertain || !q.key_note.is_empty() {
            continue;
        }
        if q.key_check.is_none() && (missing(&q.rubric) || missing(&q.notice)) {
            q.flag_key(KeyCheck::Missing);
        }
        if q.key_check.is_none() || q.rubric.contains("</") {
            continue;
        }
        let mut notes = String::new();
        let mut student = String::new();
        let mut take = |s: &str| {
            if editorial(s) {
                notes.push_str(s)
            } else {
                student.push_str(s)
            }
        };
        for block in crate::rich::blocks(&q.rubric) {
            // Keep Markdown tables, display math and delimited expressions intact.
            if block.contains('|')
                || block.contains("$$")
                || block.contains("\\[")
                || block.contains("\\(")
            {
                take(block);
                continue;
            }
            let mut start = 0;
            let mut math = false;
            for (i, ch) in block.char_indices() {
                if ch == '$' && !block[..i].ends_with('\\') {
                    math = !math
                }
                let end = i + ch.len_utf8();
                if end != block.len() && (math || !matches!(ch, '。' | '；' | '！' | '？' | '\n'))
                {
                    continue;
                }
                take(&block[start..end]);
                start = end;
            }
        }
        if !notes.is_empty() {
            q.key_note = notes.trim().to_string();
            q.rubric = student.trim().to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ai,
        domain::{Answers, Marks, breakdown},
    };
    use serde_json::json;

    #[test]
    fn editor_prompts_distinguish_the_solution_from_a_request_to_check_it() {
        assert!(editorial("等待任课教师进一步核实标准答案。"));
        assert!(editorial("答案请授课老师结合原卷补录。"));
        assert!(!editorial("把两次测量的结果相加，核对答案。"));
        assert!(!editorial("用教师提供的溶液作对照。"));
    }

    #[test]
    fn reports_only_contain_the_solution_and_keep_teacher_corrections() {
        let mut qs=ai::parse_questions(json!([{
            "text":"比较大小","options":["2","5"],"kind":"single","points":2,"correct":["B"],
            "uncertain":true,"rubric":"参考答案缺失，请教师核对。因为 $5>2$，应选 B。建议教师确认。",
            "key_note":"untrusted metadata"
        }])).unwrap();
        assert!(qs[0].key_note.is_empty());
        separate(&mut qs);
        assert!(qs[0].key_check == Some(KeyCheck::Missing));
        assert_eq!(qs[0].key_note, "参考答案缺失，请教师核对。建议教师确认。");
        assert_eq!(qs[0].rubric, "因为 $5>2$，应选 B。");
        qs[0].uncertain = false;
        let (_, _, rows) = breakdown(&qs, &Answers::new(), &Marks::new()).unwrap();
        assert_eq!(rows[0]["comment"], "因为 $5>2$，应选 B。");
        assert!(!rows.to_string().contains("教师"));
        assert!(rows[0]["question"].get("key_note").is_none());
        qs[0].rubric = "教师给出两个数，让学生比较。".into();
        separate(&mut qs);
        assert_eq!(qs[0].rubric, "教师给出两个数，让学生比较。");
    }
    #[test]
    fn separate_preserves_subjective_rules_and_draft_math() {
        let mut qs=ai::parse_questions(json!([
            {"text":"单选","options":["X","Y"],"kind":"single","points":2,"correct":[],
             "rubric":"请教师核对选项。先检查 $\\text{条件；结论}$ 再作答。"},
            {"text":"说明","kind":"written","points":4,"rubric":"请教师确认该步的两种解法。","uncertain":true},
            {"text":"单选","options":["X","Y"],"kind":"single","points":2,"correct":[],
             "rubric":"<p>请教师确认。</p>"}
        ])).unwrap();
        separate(&mut qs);
        separate(&mut qs);
        assert_eq!(qs[0].rubric, "先检查 $\\text{条件；结论}$ 再作答。");
        assert_eq!(qs[0].key_note, "请教师核对选项。");
        assert_eq!(qs[1].rubric, "请教师确认该步的两种解法。");
        assert_eq!(qs[2].rubric, "<p>请教师确认。</p>");
    }
}
