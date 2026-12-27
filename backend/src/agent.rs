//! A bounded planner for long exam papers. Models describe page contents and
//! suggest an ordered reading plan. Only the application can select PDF pages,
//! validate outputs, retry a smaller batch, or commit a question.
use super::*;
use ai::{Analysis, AnalysisInput, DocumentModel, Pages};
use checkpoint::{Checkpoint, Resumable, Target};
use domain::{Question, Questions};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use sqlx::types::Json as Data;
use std::{
    borrow::Cow,
    collections::{HashSet, VecDeque},
};
mod validation;

pub struct Run<'a> {
    pool: &'a PgPool,
    exam: &'a str,
    job: i64,
}
pub async fn status(c: &mut PgConnection, eid: &str) -> Result<Value> {
    let progress:Option<Data<Value>>=sqlx::query_scalar(
        "SELECT r.progress::jsonb || jsonb_build_object('started',r.started,'updated',r.updated,'tries',coalesce(j.tries,0),
         'due',coalesce(j.due,0),'pulse',j.pulse,'saved',(SELECT count(*) FROM analysis_parts WHERE exam=r.exam AND part NOT LIKE 'split-%'))
         FROM analysis_runs r LEFT JOIN jobs j ON j.seq=r.job
         WHERE r.exam=$1 AND NOT EXISTS(SELECT 1 FROM jobs WHERE target=r.exam AND seq<>r.job)")
        .bind(eid).fetch_optional(&mut *c).await?;
    if let Some(p) = progress {
        return Ok(p.0);
    }
    let queue:Option<(i64,i64,i64)>=sqlx::query_as(
        "SELECT tries,due,(SELECT count(*) FROM parse_jobs p WHERE p.seq<j.seq AND p.stage='paper' AND p.status='pending' AND p.due<=$1) FROM parse_jobs j WHERE exam=$2 AND stage='paper'")
        .bind(now()).bind(eid).fetch_optional(c).await?;
    Ok(queue
        .map(|(tries, due, ahead)| json!({"stage":"queued","tries":tries,"due":due,"ahead":ahead}))
        .unwrap_or(Value::Null))
}

#[derive(Deserialize, Serialize, Debug, Clone)]
struct Page {
    page: usize,
    summary: String,
    #[serde(default)]
    blank: bool,
    #[serde(default)]
    figures: usize,
    #[serde(default)]
    formulas: usize,
}
#[derive(Deserialize, Serialize, Debug, Clone)]
struct Topic {
    label: String,
    #[serde(default)]
    objective_parts: Vec<String>,
    paper: Vec<usize>,
    #[serde(default)]
    key: Vec<usize>,
    #[serde(default)]
    uncertain: bool,
}
fn generated<T: DeserializeOwned>(v: Value, warning: &str) -> Result<T> {
    serde_json::from_value(v).map_err(|_| Error::batch(warning))
}
fn page_range(pages: &[usize]) -> String {
    pages
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join("、")
}
fn interval(first: usize, last: usize) -> String {
    if first == last {
        first.to_string()
    } else {
        format!("{first}–{last}")
    }
}
fn verify_index(mut result: Vec<Page>, first: usize, last: usize) -> Result<Vec<Page>> {
    result.sort_by_key(|p| p.page);
    if result.len() != last - first + 1
        || result.iter().enumerate().any(|(i, p)| {
            p.page != first + i
                || p.summary.len() > 3000
                || (!p.blank && p.summary.trim().is_empty())
                || p.figures > 1000
                || p.formulas > 5000
        })
    {
        return Err(Error::batch("模型漏读页码或页码顺序有误"));
    }
    Ok(result)
}
fn planned(mut topics: Vec<Topic>, paper: &[Page], key: &[Page]) -> Result<Vec<Topic>> {
    let mut labels = HashSet::new();
    let mut covered = HashSet::new();
    let mut answers = HashSet::new();
    if topics.is_empty() || topics.len() > 200 {
        return Err(Error::batch("题号规划为空或超过 200 题"));
    }
    for t in &mut topics {
        t.label = t.label.trim().to_string();
        t.paper.sort_unstable();
        t.paper.dedup();
        t.key.sort_unstable();
        t.key.dedup();
        if t.objective_parts.len() > 199
            || t.objective_parts.iter().any(|n| n.chars().count() > 80)
            || t.label.is_empty()
            || t.label.chars().count() > 120
            || !labels.insert(t.label.clone())
            || t.paper.is_empty()
            || t.paper.iter().any(|p| !(1..=paper.len()).contains(p))
            || t.key.iter().any(|p| !(1..=key.len()).contains(p))
        {
            return Err(Error::batch(
                "题号重复、页码缺失或超出原卷范围，请在本卷提示中说明分组与页码",
            ));
        }
        if t.key.is_empty() {
            t.uncertain = true;
        }
        covered.extend(t.paper.iter().copied());
        answers.extend(t.key.iter().copied());
    }
    for p in paper {
        if !p.blank && !covered.contains(&p.page) {
            return Err(Error::batch(&format!(
                "规划遗漏试卷第 {} 页，请注明该页对应的题号",
                p.page
            )));
        }
    }
    if key.iter().any(|p| !p.blank && !answers.contains(&p.page)) {
        // Keep the plan usable but never silently publish incomplete matching.
        topics[0].uncertain = true;
    }
    Ok(topics)
}
// Most extractions refer to one page or to a contiguous slice. Keep the
// existing JPEG buffers even when several questions share the same page.
fn choose<'a>(pages: &'a Pages, which: &[usize]) -> Cow<'a, Pages> {
    let Some(&first) = which.first() else {
        return Cow::Borrowed(&[]);
    };
    if which.iter().copied().eq(first..first + which.len()) {
        return Cow::Borrowed(&pages[first - 1..first - 1 + which.len()]);
    }
    Cow::Owned(which.iter().map(|p| pages[p - 1].clone()).collect())
}
fn draft_pages(text: &[String], which: &[usize]) -> Vec<Value> {
    which
        .iter()
        .filter_map(|&page| {
            let s = text.get(page - 1)?.trim();
            (!s.is_empty())
                .then(|| json!({"page":page,"text":s.chars().take(5000).collect::<String>()}))
        })
        .take(5)
        .collect()
}
fn unique_pages(group: &[Topic], answer: bool) -> Vec<usize> {
    let mut pages = group
        .iter()
        .flat_map(|t| if answer { &t.key } else { &t.paper })
        .copied()
        .collect::<Vec<_>>();
    pages.sort_unstable();
    pages.dedup();
    pages
}
fn label_pages(t: &[Topic]) -> String {
    let paper = unique_pages(t, false);
    let answer = unique_pages(t, true);
    if answer.is_empty() {
        format!("试卷第 {} 页", page_range(&paper))
    } else {
        format!(
            "试卷第 {} 页，答案第 {} 页",
            page_range(&paper),
            page_range(&answer)
        )
    }
}
fn mark(q: &mut Question, msg: &str) {
    q.uncertain = true;
    if q.notice.len() + msg.len() < 3000 && !q.notice.contains(msg) {
        if !q.notice.is_empty() {
            q.notice.push(' ');
        }
        q.notice.push_str(msg);
    }
}

fn validate_batch(qs: &[Question], total: usize) -> Result<()> {
    // Check structure before checkpointing. The final cropper still verifies
    // every rectangle and replaces these temporary validation-only IDs.
    let mut test = qs.to_vec();
    layout::reconcile(&mut test, &layout::Layout::default(), total)?;
    for q in &mut test {
        for f in &mut q.figures {
            f.id = "0".repeat(32);
        }
    }
    domain::validate_questions(&test)
}
impl Resumable for Run<'_> {
    fn checkpoint(&self) -> Checkpoint<'_> {
        Checkpoint {
            pool: self.pool,
            job: self.job,
            target: Target::Paper(self.exam),
        }
    }
}
impl<'a> Run<'a> {
    pub async fn start(
        s: &'a App,
        e: &'a db::Exam,
        seq: i64,
        raw: &[u8],
        answers: &[u8],
        system: &str,
    ) -> Result<Self> {
        let mut hash = Sha256::new();
        for part in [
            b"agent-v6-numbered-layout".as_slice(),
            raw,
            answers,
            system.as_bytes(),
            prompts::FORMAT.as_bytes(),
            e.settings.scoring.as_bytes(),
            e.settings.parse_note.as_bytes(),
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        let mut tx = db::write(s).await?;
        queue::fence(&mut tx).await?;
        let profile: Option<String> =
            sqlx::query_scalar("SELECT string_agg(concat_ws('/',t.task,t.env_model,p.id,p.model,p.thinking::text,p.updated),',' ORDER BY t.task)
                FROM tasks t LEFT JOIN profiles p ON p.id=t.profile WHERE task IN ('analyze','layout')")
                .fetch_one(&mut *tx)
                .await?;
        let profile = profile.as_deref().unwrap_or_default().as_bytes();
        hash.update((profile.len() as u64).to_le_bytes());
        hash.update(profile);
        let digest = format!("{:x}", hash.finalize());
        sqlx::query(
            "DELETE FROM parse_jobs WHERE job=$1 AND stage<>'paper'
            AND EXISTS(SELECT 1 FROM analysis_runs WHERE exam=$2 AND fingerprint<>$3)",
        )
        .bind(seq)
        .bind(&e.id)
        .bind(&digest)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM analysis_runs WHERE exam=$1 AND fingerprint<>$2")
            .bind(&e.id)
            .bind(&digest)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO analysis_runs(exam,fingerprint,job,started,updated,progress) VALUES($1,$2,$3,$4,$5,'{}')
         ON CONFLICT(exam) DO UPDATE SET started=CASE WHEN analysis_runs.job<>excluded.job THEN excluded.started ELSE analysis_runs.started END,job=excluded.job,updated=excluded.updated")
          .bind(&e.id).bind(digest).bind(seq).bind(now()).bind(now()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(Self {
            pool: &s.db,
            exam: &e.id,
            job: seq,
        })
    }
    /// Isolated diagnostics must never dispatch the live marking queue.
    pub async fn isolated(pool: &'a PgPool, exam: &'a str) -> Result<Self> {
        sqlx::query("INSERT INTO analysis_runs(exam,fingerprint,job,started,updated,progress) VALUES($1,'synthetic',0,0,0,'{}')").bind(exam).execute(pool).await?;
        Ok(Self { pool, exam, job: 0 })
    }
    pub async fn process(
        &self,
        model: &dyn Analysis,
        input: AnalysisInput<'_>,
    ) -> Result<Questions> {
        if let Some(agent) = model.planner() {
            return self.large(agent, &input).await;
        }
        if let Some(qs) = self.load("single-question-set").await? {
            return Ok(qs);
        }
        self.progress(
            "extract",
            &format!(
                "正在提取 {} 页试题、{} 页答案的图表与评分规则",
                input.paper.len(),
                input.key.len()
            ),
            0,
            1,
        )
        .await?;
        queue::start_part(self.pool, "extract", "single-question-set", json!({})).await?;
        let qs = model.analyze(input).await?;
        validate_batch(&qs, input.paper.len())?;
        self.save("single-question-set", &qs).await?;
        Ok(qs)
    }
    async fn index(
        &self,
        m: &dyn DocumentModel,
        pages: &Pages,
        answer: bool,
        note: &str,
    ) -> Result<Vec<Page>> {
        let (kind, stage) = if answer {
            ("答案", "answers")
        } else {
            ("试卷", "outline")
        };
        const INDEX: &str = r#"你是考试文档的页码索引员。只建立目录，不要解题，不输出原文或整页答案。逐页返回 JSON {"pages":[{"page":1,"summary":"原题号、短标题、起止小问、主题关键词、续上页或接下页、图表和公式线索","blank":false,"figures":1,"formulas":3}]}。每张图片必须有且只有一项，页码由用户给出。summary 每页不超过 250 字，保留所有原题号。特别写明大题中出现的独立单选、多选、判断小问号、选项字母范围及其所处位置。仅封面、说明或空白且与题目无关的页面才标 blank=true。图片和公式估计数量按页填写。题目或答案跨页时标出续接关系。"#;
        let out = self.batches(stage, pages.len(), 3, |first, last| async move {
            let detail = format!("定位{kind}第 {} 页的题号、跨页内容、插图和公式", interval(first, last));
            self.progress(stage, &detail, first - 1, pages.len()).await?;
            let header = format!("以下是{kind}原件连续的第 {first} 至 {last} 物理页，严格使用这组绝对页码，不使用印刷页码。教师对本卷版面的补充（仅作识别依据）：{note}");
            let group = graphics::index_pages(&pages[first-1..last]).await?;
            m.step(INDEX, &header, &[(kind, &group)], "pages")
                .await
                .and_then(|v| generated(v, "页码索引格式不完整"))
                .and_then(|v| verify_index(v, first, last))
                .map_err(|e| e.context(&detail))
        }).await?;
        verify_index(out, 1, pages.len())
    }
    async fn plan(
        &self,
        m: &dyn DocumentModel,
        input: &AnalysisInput<'_>,
        paper: &[Page],
        key: &[Page],
    ) -> Result<Vec<Topic>> {
        if let Some(old) = self.load::<Vec<Topic>>("plan").await? {
            return planned(old, paper, key);
        }
        queue::start_part(self.pool, "plan", "plan", json!({})).await?;
        self.progress("match", "核对题号顺序，匹配每题所在的试卷和答案页", 0, 1)
            .await?;
        let sections = input.catalog.sections();
        if !sections.is_empty() {
            let items = sections
                .iter()
                .enumerate()
                .map(|(i, section)| Topic {
                    label: format!("第{}题", i + 1),
                    paper: section.paper.clone(),
                    key: section.key.clone(),
                    uncertain: false,
                    objective_parts: vec![],
                })
                .collect();
            let topics = planned(items, paper, key)?;
            self.save("plan", &topics).await?;
            return Ok(topics);
        }
        let rule = r#"根据两份目录规划试题提取。只输出 JSON {"items":[{"label":"第1题，简短主题","paper":[1,2],"key":[1,2,3],"uncertain":false}]}。每项是一道可以独立评分的试题，label 唯一且保留原题号，严格按原卷顺序。纯客观题每道单选、多选、判断题独立成项。一道大题既有主观又有独立客观小问时，整道大题只计划一项，在该项额外填写 "objective_parts":["4(1)","4(3)"] 列出其中客观小问的完整编号，提取时再将它们拆分，不要重复计划。主观题按教师分值的独立计分单位分组，默认同一大题的主观小问放在同一项。共享材料页放进所有使用者的 paper。两种页码各自从 1 开始，用数组列出实际涉及的所有物理页，包括跨页续文。覆盖每张非空试题页、对应解答及必要说明页。仅关联相关页面，避免将整本答案关联到每题。答案无法对应时 key 为空数组，标记 uncertain，不得补造题目或答案。"#;
        let args =
            json!({"paper":paper,"key":key,"teacher_note":input.note,"scoring":input.scoring});
        let mut brief = args.to_string();
        let mut correcting = false;
        let topics = loop {
            let data = m
                .step(rule, &brief, &[], "items")
                .await
                .map_err(|e| e.context("题号与答案匹配"))?;
            let result =
                generated(data, "题号与页码规划格式有误").and_then(|t| planned(t, paper, key));
            match result {
                Ok(topics) => break topics,
                Err(e) if !correcting => {
                    // Only feed our local validation message back, never the upstream response.
                    self.progress("match", "核对遗漏和重复的题号，重新匹配相关页面", 0, 1)
                        .await?;
                    brief = json!({"sources":args, "validation_error":e.message, "instruction":"重新核对目录，修正上次的错误，输出完整的题号和物理页码清单。"}).to_string();
                    correcting = true;
                }
                Err(e) => return Err(e.context("题号与答案匹配")),
            }
        };
        self.save("plan", &topics).await?;
        Ok(topics)
    }
}
struct Extract<'a> {
    agent: &'a dyn DocumentModel,
    input: &'a AnalysisInput<'a>,
    topics: &'a [Topic],
}
impl Run<'_> {
    // Long solutions are reduced one page at a time before the final matching
    // turn. Never ask a model to read the full answer book for an individual item.
    async fn transcribe(
        &self,
        x: &Extract<'_>,
        start: usize,
        pages: &[usize],
        answer: bool,
    ) -> Result<Vec<Value>> {
        let source = if answer { x.input.key } else { x.input.paper };
        let book = if answer { "答案" } else { "试卷" };
        let mut parts = Vec::new();
        for &n in pages {
            let id = format!("page-{start}-{book}-{n}");
            if let Some(v) = self.load::<Value>(&id).await? {
                parts.push(v);
                continue;
            }
            let detail = format!(
                "第 {} 题内容较长，单独摘取{book}第 {n} 页的公式、图表及续文",
                start + 1
            );
            self.progress("extract", &detail, start, x.topics.len())
                .await?;
            let system = r#"只提取指定题目在这张原页上的片段。返回 {"fragment":"该题在此页的原文、题号、表格、公式、数值与必要图片位置"}，不要回答问题或猜测缺失内容。数学公式保留 LaTeX，化学反应式保留原条件和符号，表格按 Markdown 原样转写。试题的图片、结构式、复杂公式只标明原页号、所处段落和简短描述，不要估计坐标。答案页只提取该题的参考答案、关键推导和逐步赋分，禁止把答案当作试题图片。JSON 内的 LaTeX 反斜杠必须双写。"#;
            let args = json!({"book":book,"page":n,"target":x.topics[start],"note":x.input.note});
            let v = x
                .agent
                .step(
                    system,
                    &args.to_string(),
                    &[(book, &source[n - 1..n])],
                    "fragment",
                )
                .await
                .map_err(|e| e.context(&detail))?;
            let text = v
                .as_str()
                .filter(|t| !t.trim().is_empty() && t.len() <= 30000)
                .ok_or_else(|| Error::batch("跨页片段未能完整转写").context(&detail))?;
            let value = json!({"page":n,"fragment":text});
            self.save(&id, &value).await?;
            parts.push(value);
        }
        Ok(parts)
    }
    async fn extract(
        &self,
        x: &Extract<'_>,
        start: usize,
        end: usize,
        reduce: bool,
    ) -> Result<Vec<Questions>> {
        let topics = &x.topics[start..end];
        let p = unique_pages(topics, false);
        let k = unique_pages(topics, true);
        let mut paper_notes = vec![];
        let mut answer_notes = vec![];
        let paper: Cow<'_, Pages> = if p.len() > 3 || (reduce && p.len() > 1) {
            paper_notes = self.transcribe(x, start, &p, false).await?;
            Cow::Borrowed(&[])
        } else {
            choose(x.input.paper, &p)
        };
        let key: Cow<'_, Pages> =
            if k.len() > 3 || (!k.is_empty() && reduce) || p.len() + k.len() > 5 {
                answer_notes = self.transcribe(x, start, &k, true).await?;
                Cow::Borrowed(&[])
            } else {
                choose(x.input.key, &k)
            };
        let system = format!(
            "{}\n{}\n本次只负责指定题目。按 targets 中的顺序提取，顶层恰好返回 {} 项。混合题的客观小问（含 targets.objective_parts 提示和原卷上发现的其他独立选择或判断）放在所属题 embedded 中，在原文处标记位置，父题分值填写大题总分。只读目标，忽略其他题目。paper_pages、answer_pages 均为各自 PDF 的物理页码，图片按页码列表排序，返回 page、figures.page 必须使用试卷的绝对物理页码。若提供 fragments，则这些是原页已摘取的转录片段，按其绝对页码拼合。不得使用答案页裁图。跨页、表格、公式、结构式必须原位保留。数学公式写为 $...$ 或 $$...$$，化学式、反应式优先用 mhchem。复杂公式和结构式另附原图，原公式图注以“原公式”开头。若材料不足，标 uncertain 并在 notice 中说明，切勿把缺失内容编进题目。",
            x.input.system,
            prompts::FORMAT,
            topics.len()
        );
        let hints = x
            .input
            .layout
            .candidates
            .iter()
            .filter(|r| p.contains(&(r.page as usize)))
            .collect::<Vec<_>>();
        let mut data = json!({"targets":topics,"scoring_markdown":x.input.scoring,"teacher_note":x.input.note,"paper_pages":p,"answer_pages":k,
          "paper_fragments":paper_notes,"answer_fragments":answer_notes,"layout_hints":hints,
          "draft_text":{"paper":draft_pages(&x.input.layout.draft_text,&p),"key":draft_pages(&x.input.layout.key_text,&k)}});
        if let Some(sections) = x.input.catalog.sections().get(start..end) {
            data["printed"]=Value::Array(sections.iter().enumerate().map(|(i,s)|
                json!({"source_no":(start+i+1).to_string(),"choices":s.options(),"missing_key":s.missing()})
            ).collect());
        }
        let mut pics = vec![];
        let plabel = format!("试卷原页 {}，依次为", page_range(&p));
        let klabel = format!("答案原页 {}，禁止取图，依次为", page_range(&k));
        if !paper.is_empty() {
            pics.push((plabel.as_str(), paper.as_ref()))
        }
        if !key.is_empty() {
            pics.push((klabel.as_str(), key.as_ref()))
        }
        let raw = x
            .agent
            .step(&system, &data.to_string(), &pics, "questions")
            .await?;
        let rows = raw
            .as_array()
            .filter(|a| a.len() == topics.len())
            .ok_or_else(|| {
                Error::batch(&format!(
                    "需要提取 {} 题，返回的题目数量不符，请检查题号和小问划分",
                    topics.len()
                ))
            })?;
        let mut qs = Vec::new();
        for (index, (row, t)) in rows.iter().zip(topics).enumerate() {
            let mut group = self
                .validate_item(x, start + index, row, &data, &pics, &system)
                .await?;
            if let Some(section) = x.input.catalog.sections().get(start + index) {
                section.verify(start + index + 1, &mut group);
            }
            for q in &mut group {
                if q.page.is_none_or(|n| !t.paper.contains(&(n as usize))) {
                    q.page = Some(t.paper[0] as u32);
                    if t.paper.len() > 1 {
                        mark(q, "题干跨页，请核对起始页。")
                    }
                }
                if t.uncertain || t.key.is_empty() {
                    mark(q, "题号或部分答案页未完整匹配，请核对参考答案和分值。");
                }
                for f in &mut q.figures {
                    if !t.paper.contains(&(f.page as usize)) {
                        f.page = q.page.unwrap_or(t.paper[0] as u32);
                        f.rect = figures::WHOLE;
                    }
                }
            }
            validate_batch(&group, x.input.paper.len())?;
            qs.push(group);
        }
        Ok(qs)
    }
    async fn large(&self, m: &dyn DocumentModel, input: &AnalysisInput<'_>) -> Result<Questions> {
        let (paper, key) = tokio::join!(
            self.index(m, input.paper, false, input.note),
            self.index(m, input.key, true, input.note)
        );
        let (paper, key) = (paper?, key?);
        let topics = self.plan(m, input, &paper, &key).await?;
        let x = Extract {
            agent: m,
            input,
            topics: &topics,
        };
        let mut parts = VecDeque::new();
        let mut i = 0;
        while i < topics.len() {
            let mut end = i + 1;
            let info = &paper[topics[i].paper[0] - 1];
            if topics[i].paper.len() == 1 && info.figures <= 3 && info.formulas <= 5 {
                while end < topics.len()
                    && end - i < 3
                    && topics[end].paper == topics[i].paper
                    && unique_pages(&topics[i..=end], true).len() <= 3
                {
                    end += 1;
                }
            }
            parts.push_back((i, end));
            i = end;
        }
        let total = topics.len();
        let completed = std::sync::atomic::AtomicUsize::new(0);
        let completed = &completed;
        let x = &x;
        let batches = checkpoint::parallel(
            parts.into(),
            queue::Pool::Parse.size(),
            |range| async move {
                let mut parts = VecDeque::from([range]);
                let mut groups = Vec::new();
                while let Some((start, end)) = parts.pop_front() {
                    let part = format!("items-{start}-{end}");
                    let split = format!("split-{part}");
                    if let Some(old) = self.load::<Vec<Questions>>(&part).await? {
                        completed.fetch_add(old.len(), std::sync::atomic::Ordering::Relaxed);
                        groups.extend(old);
                        continue;
                    }
                    let reduced = self.load::<bool>(&split).await?.unwrap_or(false);
                    let group = &x.topics[start..end];
                    let detail = format!(
                        "提取第 {} 题的图文与评分标准（{}）",
                        interval(start + 1, end),
                        label_pages(group)
                    );
                    if !reduced || group.len() == 1 {
                        self.progress(
                            "extract",
                            &detail,
                            completed.load(std::sync::atomic::Ordering::Relaxed),
                            total,
                        )
                        .await?;
                        let stage = if reduced {
                            "extract-reduced"
                        } else {
                            "extract"
                        };
                        queue::start_part(
                            self.pool,
                            stage,
                            &part,
                            json!({"first":start+1,"last":end}),
                        )
                        .await?;
                        match self.extract(x, start, end, reduced).await {
                            Ok(qs) => {
                                self.save(&part, &qs).await?;
                                let done = completed
                                    .fetch_add(qs.len(), std::sync::atomic::Ordering::Relaxed)
                                    + qs.len();
                                self.progress(
                                    "extract",
                                    &format!("已提取 {done} / {total} 题"),
                                    done,
                                    total,
                                )
                                .await?;
                                groups.extend(qs);
                                continue;
                            }
                            Err(e)
                                if !reduced
                                    && e.can_split()
                                    && (group.len() > 1
                                        || !group[0].key.is_empty()
                                        || group[0].paper.len() > 1) =>
                            {
                                self.save(&split, &true).await?;
                                if group.len() == 1 {
                                    parts.push_front((start, end));
                                    continue;
                                }
                            }
                            Err(e) => return Err(e.context(&detail)),
                        }
                    }
                    let mid = (start + end) / 2;
                    parts.push_front((mid, end));
                    parts.push_front((start, mid));
                }
                Ok(groups)
            },
        )
        .await?;
        let mut groups = batches.into_iter().flatten().collect::<Vec<_>>();
        validation::sequence(&mut groups);
        // A source target and its extracted objective parts keep the same
        // page mapping, even if neighbouring batches were split or resumed.
        let mut out = vec![];
        let mut mapping = vec![];
        for (group, t) in groups.into_iter().zip(&topics) {
            for mut q in group {
                q.key_pages = t.key.iter().map(|p| *p as u32).collect();
                mapping.push(t.clone());
                out.push(q);
            }
        }
        validate_batch(&out, input.paper.len())?;
        audit(&mut out, &mapping, &paper);
        Ok(out)
    }
}

fn audit(qs: &mut [Question], topics: &[Topic], paper: &[Page]) {
    // Make a missed diagram or formula actionable without inventing content.
    // The subsequent visual pass resolves these warnings using the original page.
    for p in paper
        .iter()
        .filter(|p| !p.blank && (p.figures > 0 || p.formulas > 0))
    {
        let mut which = None;
        let mut math = false;
        let mut art = 0;
        for (i, (t, q)) in topics.iter().zip(qs.iter()).enumerate() {
            if !t.paper.contains(&p.page) {
                continue;
            }
            which.get_or_insert(i);
            art += q
                .figures
                .iter()
                .filter(|f| f.page as usize == p.page)
                .count();
            math |= std::iter::once(&q.text).chain(&q.options).any(|s| {
                s.contains('$')
                    || s.contains("\\(")
                    || s.contains("\\[")
                    || s.contains("<sup>")
                    || s.contains("<sub>")
            });
        }
        if let Some(i) = which
            && (p.figures > art || (p.formulas > 0 && !math && art == 0))
        {
            let q = &mut qs[i];
            mark(
                q,
                &format!("第 {} 页的图表或公式可能遗漏，请对照原卷核对。", p.page),
            );
        }
    }
    let mut found = HashSet::new();
    for q in qs {
        if !found.insert(q.text.trim().to_string()) {
            mark(q, "该题与前面的题干相同，请核对是否重复提取。")
        }
    }
}
