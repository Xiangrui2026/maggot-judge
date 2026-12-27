//! Small synthetic PDF used for end-to-end smoke tests, never user data.
pub fn pdf(lines: &[&str]) -> Vec<u8> {
    let text = lines
        .iter()
        .map(|l| format!("({l}) Tj 0 -42 Td\n"))
        .collect::<String>();
    let stream = format!("BT /F1 16 Tf 40 760 Td {text}ET");
    document(&stream)
}
/// Source-only vector art and a ruled table. No bundled external resources.
pub fn illustrated() -> Vec<u8> {
    document(
        r#"BT /F1 15 Tf 38 740 Td (1. Which shape has four sides?) Tj
        0 -84 Td (A.) Tj 278 0 Td (B.) Tj
        -278 -155 Td (2. Use the table below. Solve 2x = 6. Show your work.) Tj
        70 -96 Td (Input) Tj 160 0 Td (Output) Tj
        -160 -40 Td (x) Tj 160 0 Td (3) Tj ET
        0.11 0.24 0.62 RG 2 w
        85 607 m 140 708 l 195 607 l h S
        380 607 101 101 re S
        0.12 0.22 0.36 RG 1 w
        76 350 341 80 re S
        250 350 m 250 430 l S 76 390 m 417 390 l S"#,
    )
}
#[cfg(test)]
pub fn bitmap(scan: bool) -> Vec<u8> {
    let prefix = if scan {
        ""
    } else {
        "BT /F1 16 Tf 40 710 Td (1. Find the two colors shown below.) Tj ET"
    };
    let pixels = (0..16)
        .map(|_| "214E9C".repeat(8) + &"D55128".repeat(8))
        .collect::<String>();
    document(&format!(
        "{prefix}\nq 240 0 0 120 112 478 cm BI /W 16 /H 16 /CS /RGB /BPC 8 /F /AHx ID\n{pixels}>\nEI Q"
    ))
}
pub(crate) fn document(stream: &str) -> Vec<u8> {
    repeated(stream, 1)
}
// Each page has its own object so the page tree and the physical page indices
// are real, even when a test deliberately repeats the same diagram.
fn repeated(stream: &str, pages: usize) -> Vec<u8> {
    let kids = (0..pages)
        .map(|i| format!("{} 0 R", i + 5))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ),
    ];
    for _ in 0..pages {
        objects.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>".into());
    }
    let size = objects.len() + 1;
    let mut data = String::from("%PDF-1.4\n");
    let mut xref = format!("xref\n0 {size}\n0000000000 65535 f \n");
    for (i, obj) in objects.iter().enumerate() {
        xref += &format!("{:010} 00000 n \n", data.len());
        data += &format!("{} 0 obj\n{obj}\nendobj\n", i + 1);
    }
    let start = data.len();
    data += &format!("{xref}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n");
    data.into_bytes()
}
#[cfg(test)]
pub fn dense(pages: usize) -> Vec<u8> {
    let mut stream = String::from(
        "BT /F1 15 Tf 35 752 Td (Kinetics. Read the plots.) Tj ET\n0.12 0.3 0.7 RG 2 w\n",
    );
    for line in 0..4 {
        for col in 0..4 {
            let (x, y) = (40 + col * 140, 65 + line * 172);
            stream += &format!(
                "q 1 0 0 1 {x} {y} cm 0 114 m 0 0 l 100 0 l S 4 100 m 25 42 56 15 95 10 c S Q\n"
            );
        }
    }
    repeated(&stream, pages)
}

pub async fn smoke(s: &crate::App, models: [crate::ai::Vision; 4]) -> crate::Result<()> {
    use crate::{
        ai::{Analysis, Calculator},
        check,
        domain::*,
        papers::images,
    };
    let [model, reader, grader, calculator] = models;
    let (paper, words) = crate::papers::render(s, &illustrated()).await?;
    let layout = crate::layout::detect(&paper, &words)?;
    check(layout.regions.len() >= 3, "原卷版面检测失败")?;
    let key = images(
        s,
        &pdf(&[
            "1. B [2 points].",
            "2. Divide by 2 [3 points]. x = 3 [2 points].",
        ]),
    )
    .await?;
    let sheet = images(
        s,
        // The wrong choice is intentional. A reader inferring the answer from
        // the question instead of reading the sheet must fail this test.
        &pdf(&["1. My answer: A", "2. Divide both sides by 2. x = 6/2 = 3."]),
    )
    .await?;
    // Exercise the real checkpointed recognition and marking path without
    // creating users, attempts or jobs in the operator's database.
    let pool = crate::pg::diagnostic().await?;
    sqlx::query("INSERT INTO exams(id, owner,author,settings,state,created,paper_source,key_source) VALUES('exam','test','test','{}','published',1,'test','test')").execute(&pool).await?;
    sqlx::query("INSERT INTO attempts(id,exam,student,name,imported,state,started,deadline) VALUES('sheet','exam','test','test',true,'queued',1,2)").execute(&pool).await?;
    let agent = crate::agent::Run::isolated(&pool, "exam").await?;
    let input = crate::ai::AnalysisInput {
        catalog: &Default::default(),
        paper: &paper,
        key: &key,
        scoring: "第 1 题 2 分，第 2 题 5 分",
        note: "第 1 题的两个选项都是图片，按从左到右保留两张图。第 2 题表格只抄录为 Markdown 表格。保留原英文。",
        system: crate::prompts::DEFAULT,
        layout: &layout,
    };
    let mut q = agent.process(&model, input).await?;
    if let Some(planner) = model.planner() {
        agent
            .align(
                crate::placement::Task {
                    model: planner,
                    pages: &paper,
                    layout: &layout,
                    note: input.note,
                    force: true,
                },
                &mut q,
            )
            .await?;
    }
    crate::layout::reconcile(&mut q, &layout, paper.len())?;
    let assets = crate::figures::materialize(&paper, &mut q)?;
    validate_questions(&q)?;
    check(
        q.len() == 2 && q[0].correct == ["B"] && q[1].written(),
        "解析未通过",
    )?;
    check(
        q[0].options.len() == 2
            && q[0].options.iter().all(|s| s.contains("[[图"))
            && q[0].figures.len() >= 2
            && q[1].text.contains('|'),
        "图表未完整提取",
    )?;
    println!(
        "Analysis, option images and table OK ({} crops)",
        assets.len()
    );
    crate::figures::replace_assets(&mut *pool.acquire().await?, "exam", &assets).await?;
    let run = crate::grading::Run::start(&pool, "exam", "sheet", 1, &q, &sheet).await?;
    let scan = run.scan(&reader, &q, &sheet).await?;
    let ans = scan.answers;
    check(
        scan.warning.is_none()
            && ans.get(&1).is_some_and(|v| v == &["A"])
            && objective(&q, &ans)? == 0,
        "识别未通过",
    )?;
    println!("Recognition OK");
    let draft = run.written(&grader, &q, &sheet).await?;
    if let Some(note) = draft.warning {
        println!(
            "Grading flagged for review ({count} notices)",
            count = note.lines().count()
        );
    }
    let marks = draft.marks;
    check(subjective(&q, &marks)? == 500, "评分未通过")?;
    println!("Grading OK");
    let settings=serde_json::from_value::<Settings>(serde_json::json!({
        "title":"Synthetic","opens":1,"closes":2,"minutes":1,"private":false,"pause":false,
        "leaderboard":false,"rules":"第 1 题原始分乘以 2，第 2 题原始分乘以 3，两项相加。","maximum":19
    })).unwrap();
    let (_, _, rows) = breakdown(&q, &ans, &marks)?;
    let result = calculator.calculate(&settings, &rows).await?;
    result.validate(&settings)?;
    check(cents(result.score) == 1500, "折算未通过")?;
    println!("Markdown conversion OK");
    // The original label deliberately has no relationship to the online
    // number. Reading the printed question number as the answer key is wrong.
    let paper = images(
        s,
        &pdf(&[
            "7. A mixed question. Total 8 points.",
            "7.1 Single choice. Which is bigger? A. 2   B. 5   [2 points]",
            "7.2 Explain the comparison. [4 points]",
            "7.3 True or false: Five is odd. [2 points]",
        ]),
    )
    .await?;
    let key = images(
        s,
        &pdf(&[
            "7.1 B. 5 is greater than 2. [2 points]",
            "7.2 5 - 2 = 3 is positive. [4 points]",
            "7.3 True. [2 points]",
        ]),
    )
    .await?;
    let sheet = images(
        s,
        &pdf(&[
            "7.1  My final answer is A.",
            "7.2  5 - 2 = 3 > 0.",
            "7.3  False.",
        ]),
    )
    .await?;
    let mixed = model
        .analyze(crate::ai::AnalysisInput {
            catalog: &Default::default(),
            paper: &paper,
            key: &key,
            layout: &Default::default(),
            system: crate::prompts::DEFAULT,
            note: "原卷第 7 题为一道混合题，请保持小问原号 7.1、7.2、7.3。",
            scoring: "第 7 题合计 8 分。7.1 单选 2 分，7.2 说明理由 4 分，7.3 判断 2 分。",
        })
        .await?;
    validate_questions(&mixed)?;
    check(
        mixed.len() == 3
            && mixed[0].written()
            && cents(mixed[0].points) == 400
            && crate::origins::labels(&mixed[0]).eq(["7.1", "7.3"])
            && mixed[1].kind == Kind::Single
            && mixed[1].correct == ["B"]
            && mixed[2].kind == Kind::Bool
            && mixed[2].correct == ["A"],
        "混合题拆分、原位标注或分值核算未通过",
    )?;
    let second = crate::grading::Run::start(&pool, "exam", "sheet", 2, &mixed, &sheet).await?;
    let scan = second.scan(&reader, &mixed, &sheet).await?;
    check(
        scan.warning.is_none()
            && scan.answers.get(&2).is_some_and(|v| v == &["A"])
            && scan.answers.get(&3).is_some_and(|v| v == &["B"])
            && objective(&mixed, &scan.answers)? == 0,
        "按混合题原卷编号识别未通过",
    )?;
    println!("Mixed question, inline references and original answer numbers OK");
    Ok(())
}
