# Maggot Judge

[考试大厅](https://judge.shitpool.click/) · [使用说明及文件名规范](docs/guide.md) · [服务状态](https://status.shitpool.click/) · [持续集成](https://github.com/Xiangrui2026/maggot-judge/actions)

Maggot Judge 是一个 Rust 和 Angular 分离部署的开源考试系统。教师可以用石库排版卷或本地 PDF 组合试卷和参考答案，填写 Markdown 评分规则，核对图表并发布。学生使用 IAM 登录、在线作答、上传答题纸并下载个人成绩报告。

## 组成

- **backend** 使用 Axum、SQLx 和 PostgreSQL 17 保存考试、题库、原卷、插图、答卷、任务与复核历史。解析、答卷预处理、按题评分和汇总使用独立并发池。PostgreSQL 负责排队、租约与断点，计时收卷独立运行。
- **frontend** 使用 Angular 21、NG-ZORRO、Tiptap、KaTeX 和 PDF.js。成绩报告在浏览器内按个人可见内容排版，导出 A4 PDF。开发与生产都使用同源 `/api`。
- **deploy** 包含 Caddy、Docker Compose、IAM 和石库的只读数据库接口、部署脚本及 systemd 单元。脚本面向现有 Maggot 主机，部署到其他环境前应调整网络、域名、卷、数据库角色和 OIDC 配置。

## 本地运行

需要 Rust 1.98、Node.js 24、PostgreSQL 17 和 Poppler。请先为当前会话设置指向独立测试库的环境变量 `TEST_DATABASE_URL`。确认 `pdfinfo`、`pdftoppm`、`pdftohtml` 与 `pdftotext` 都在 PATH 中。推荐同时安装 `pdftocairo` 以提取试卷中的矢量图。以下命令在仓库根目录的两个 PowerShell 窗口中分别执行。

```powershell
Set-Location backend
$env:JUDGE_DEV='1'
$env:JUDGE_DEMO_AI='1'
cargo run --locked
```

```powershell
Set-Location frontend
npm.cmd ci
npm.cmd start
```

访问 [本地开发站](http://127.0.0.1:4200/)。开发 API 只监听 127.0.0.1:8090。调试模式可切换模拟教师、管理员或学生，模型返回固定示例题和等比折算结果。请使用虚构资料。生产构建禁用模拟登录和模拟模型。

## 模型与权限

管理员在「模型管理」里可为语言模型选择默认、关闭、低、中、高五档思考强度，调档无需重新填写密钥。旧版 DeepSeek 配置沿用关闭，低中高均为开启。强度越高，耗时和费用可能越大。解析、阅卷和核算会显示等待、思考、接收等阶段，仅记录字节数。接口明确拒绝思考或流式参数时允许切换到模型默认强度或非流式回复，结构化结果仍须通过校验。

混合题中独立判分的客观小问会保留原卷标记，学生可在原文与答题卡之间跳转。学生上传「整卷 PDF」或教师批量登记线下答卷时，客观题从答卷原页识别，教师可按页复核。详见[作答方式和文件名规范](docs/guide.md)。

后台可分别选择试卷解析、答题卡识别、主观题评分和 Markdown 成绩折算模型，还可以为简单填空、复杂推导等指定不同模型。[模型接口](backend/src/ai.rs)把文档处理、试卷结构和成绩折算与服务商协议隔离。客观题按题目规则在 Rust 中计分，分数以百分之一分为单位存储。主观题、扫描卷和自定义折算需要教师复核。成绩修改保留历史记录。

[服务商适配层](backend/src/ai/provider.rs) 通过 `multi-llm-lib` 调用 Chat Completions、DeepSeek、兼容网关和 Anthropic Messages。管理员可以测试连接并查看实际响应模式。

[版面解析](backend/src/layout_api.rs) 支持 [MinerU](https://mineru.net/apiManage/docs)。在非模拟服务启动前注入 `MINERU_API_KEY`，然后在「模型管理 → MinerU 版面解析」选用环境变量模型并点击「保存版面设置」。也可在此添加或更换加密密钥、测试连接和停用。只有启用后才向 MinerU 发送试题页，接口不可用时自动使用本地 PDF 位图、矢量图和墨迹信息。详见[配置和数据范围](docs/guide.md#mineru-版面解析)。

[试卷解析](backend/src/agent.rs)、[配图校对](backend/src/placement.rs)、[答卷索引](backend/src/grading/index.rs)共用[分批与断点保存](backend/src/checkpoint.rs)。[主观题评分](backend/src/worker/marking.rs)逐题并发调用，按作答页取证。题目裁框与像素处理见[图像模块](backend/src/graphics.rs)。教师通过[进度接口](backend/src/progress.rs)接收处理阶段、完成量和各主观题的进度。修改评分标准后可以仅重阅一道题。详见[流式处理与故障恢复](docs/streaming.md)。

通过 OIDC 授权码与 PKCE 登录。受保护的请求会校验 IAM 会话与当前角色。只有布尔属性 `iam-teacher` 为真的用户能创建考试。仅通过双因素验证的最高管理员可分配模型、更新 API Key 和编辑[解析系统提示词](backend/src/analysis-default.md)。支持内置服务和公网 HTTPS 的 OpenAI 兼容服务，详见[配置说明](docs/guide.md#自定义-openai-兼容服务)。

模型密钥由后端使用 AES-256-GCM 加密。主密钥 `JUDGE_MASTER` 由部署方生成，取 32 个随机字节的 Base64 值。它与 `OIDC_SECRET`、`IAM_DB`、`IDENTITY_DB`、`SHIKU_DB` 一起保存在服务器受限环境文件中。应单独安全备份主密钥和数据库。严禁将真实凭据、试卷、名单、答卷、数据库和运行日志提交到 Git。

## 验证与部署

先关闭占用 8090 端口的开发服务，再按以下顺序运行。Windows 浏览器测试使用本机 Chrome，在 Linux 上需要先安装 Playwright Chromium。

```powershell
Set-Location backend
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
Set-Location ../frontend
npm.cmd ci
npm.cmd run build
npm.cmd run e2e
```

测试使用独立数据库、模拟身份和合成 PDF。要单独检查 MinerU，可在已注入 `MINERU_API_KEY` 的进程中从仓库根目录执行 `./backend/target/debug/maggot-judge --mineru-smoke vlm`（Windows 程序名加 `.exe`）。这会上传一张合成试题页并消耗额度，无需连接数据库或提供其他模型。真实模型验收可以在配置好模型的服务端运行 `/app/judge --ai-smoke`，会使用生成的样卷向已分配的服务发起计费请求，不读取学生答卷。

[GitHub Actions](.github/workflows) 运行格式、数据库接口、Rust、Angular、浏览器和 Linux 发布构建检查。主分支通过后，工作流将二进制、静态资源、提交号和校验和发布到 `production` 分支。服务器定时拉取并校验制品，启动容器后检查 `/api/health`。服务器密码与模型密钥无需上传 GitHub。部署只接受带有 PostgreSQL 兼容标记的制品。只有成功使用同一版表结构的服务端版本才可自动回退。

## 许可

[MIT](LICENSE)

## 业务数据库

服务端使用 PostgreSQL 17，连接由受限环境文件中的 `JUDGE_DATABASE_URL` 提供。启动时核对库名、应用、表结构版本和迁移验证标记。生产库从 v1 更新时，先停写并迁移至 v2，再启动新程序。请参阅[数据库部署、备份与恢复](deploy/postgres.md)。

本地调试和自动化测试先设置 `TEST_DATABASE_URL`，使用独立 PostgreSQL 测试库和有权创建 schema 的测试账号。调试程序可通过 `TEST_SCHEMA` 指定以 `test_` 开头的隔离空间来跨重启复用数据。回归测试不使用生产凭据。
