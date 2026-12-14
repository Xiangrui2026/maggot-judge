# Maggot Judge

[考试大厅](https://judge.shitpool.click/) · [使用说明及文件名规范](docs/guide.md) · [服务状态](https://status.shitpool.click/) · [持续集成](https://github.com/Xiangrui2026/maggot-judge/actions)

Maggot Judge 是一个 Rust 和 Angular 分离部署的开源考试系统。教师可以用石库排版卷或本地 PDF 组合试卷和参考答案，填写 Markdown 评分规则，核对图表并发布。学生使用 IAM 登录、在线作答、上传答题纸并下载个人成绩报告。

## 组成

- **backend** 使用 Axum、SQLx 和 SQLite WAL 保存考试、题库、原卷、插图、答卷、任务与复核历史。每个实例运行一个串行阅卷队列和独立的计时收卷任务，重启后继续处理。
- **frontend** 使用 Angular 21、NG-ZORRO、Tiptap、KaTeX 和 PDF.js。成绩报告在浏览器内按个人可见内容排版，导出 A4 PDF。开发与生产都使用同源 `/api`。
- **deploy** 包含 Caddy、Docker Compose、IAM 和石库的只读数据库接口、部署脚本及 systemd 单元。脚本面向现有 Maggot 主机，部署到其他环境前应调整网络、域名、卷、数据库角色和 OIDC 配置。

## 本地运行

需要 Rust 1.98、Node.js 24 和 Poppler。确认 `pdfinfo`、`pdftoppm`、`pdftohtml` 与 `pdftotext` 都在 PATH 中。以下命令在仓库根目录的两个 PowerShell 窗口中分别执行。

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

[模型接口](backend/src/ai.rs)分为 Analysis（试卷解析）、Recognition（扫描答题卡识别）、Grading（主观题评分）和 Calculator（Markdown 成绩折算）。客观题按题目规则在 Rust 中计分，分数以百分之一分为单位存储。主观题、扫描卷和自定义折算需要教师复核。成绩修改保留历史记录。

长卷由[分批解析模块](backend/src/agent.rs)处理。模型只接收指定页面或目录，无权访问文件系统、数据库或任意工具。处理结果按输入指纹暂存，失败时可缩小批次继续。[统一服务商适配层](backend/src/ai/provider.rs)为所有任务开启流式请求，支持[OpenAI 与 Anthropic 的流式事件](backend/src/stream.rs)，可识别普通 JSON 回包。解析后逐页执行[图片定位与独立校对](backend/src/placement.rs)，裁框与原始像素处理见[图像模块](backend/src/graphics.rs)。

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

测试使用独立数据库、模拟身份和合成 PDF。真实模型验收可以在配置好模型的服务端运行 `/app/judge --ai-smoke`，会使用生成的样卷向已分配的服务发起计费请求，不读取学生答卷。

[GitHub Actions](.github/workflows) 运行格式、数据库接口、Rust、Angular、浏览器和 Linux 发布构建检查。主分支通过后，工作流将二进制、静态资源、提交号和校验和发布到 `production` 分支。服务器定时拉取并校验制品，启动容器后检查 `/api/health`。服务器密码与模型密钥无需上传 GitHub。部署主机需要 Python 3 及 sqlite3 模块。发布前请备份数据库。脚本会记录成功版本的数据库迁移编号，只有前后编号一致且已确认上一版支持该编号时才自动回退。跨版本迁移后应先排查新程序或部署兼容修复，避免运行不兼容的旧程序。

## 许可

[MIT](LICENSE)
