//! Small text-only PDF used for end-to-end smoke tests, never user data.
pub fn pdf(lines: &[&str]) -> Vec<u8> {
    let text = lines
        .iter()
        .map(|l| format!("({l}) Tj 0 -42 Td\n"))
        .collect::<String>();
    let stream = format!("BT /F1 16 Tf 40 760 Td {text}ET");
    let objects=[
  "<< /Type /Catalog /Pages 2 0 R >>".into(),
  "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
  "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".into(),
  "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
  format!("<< /Length {} >>\nstream\n{stream}\nendstream",stream.len())
 ];
    let mut data = String::from("%PDF-1.4\n");
    let mut xref = String::from("xref\n0 6\n0000000000 65535 f \n");
    for (i, obj) in objects.iter().enumerate() {
        xref += &format!("{:010} 00000 n \n", data.len());
        data += &format!("{} 0 obj\n{obj}\nendobj\n", i + 1);
    }
    let start = data.len();
    data += &format!("{xref}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n");
    data.into_bytes()
}
pub async fn smoke(s: &crate::App) -> crate::Result<()> {
    use crate::{check, domain::*, papers::images};
    let paper = images(
        s,
        &pdf(&[
            "1. Single choice [2 points]: How much is 2+2?",
            "A. 3        B. 4        C. 5",
            "2. Written [5 points]: Solve 2x = 6. Show your work.",
        ]),
    )
    .await?;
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
        &pdf(&["1. My answer: B", "2. Divide both sides by 2. x = 6/2 = 3."]),
    )
    .await?;
    let q = s
        .vault
        .analysis(&s.db)
        .await?
        .analyze(&paper, &key, "第 1 题 2 分，第 2 题 5 分")
        .await?;
    validate_questions(&q)?;
    check(
        q.len() == 2 && q[0].correct == ["B"] && q[1].written(),
        "解析未通过",
    )?;
    println!("Analysis OK");
    let ans = s.vault.recognition(&s.db).await?.read(&q, &sheet).await?;
    check(objective(&q, &ans)? == 200, "识别未通过")?;
    println!("Recognition OK");
    let marks = s.vault.grading(&s.db).await?.grade(&q, &sheet).await?;
    check(subjective(&q, &marks)? == 500, "评分未通过")?;
    println!("Grading OK");
    Ok(())
}
