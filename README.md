# Maggot Judge

基于 Rust、Angular 与 Maggot IAM 的考试系统。支持公开考试、按用户名或已验证邮箱邀请、石库排版卷和自有 PDF 混合组卷、在线答题卡、限时交卷、扫描件批量登记、AI 阅卷和教师复核。

## 服务端

Rust 1.98、Axum 和 SQLx。Judge 独立使用 SQLite WAL 保存考试、试题、答卷、PDF、阅卷队列和复核记录。生产环境用 OIDC 授权码与 PKCE 登录，在每次受保护的请求中检查 IAM 会话和权限。使用 `iam-teacher` 布尔属性授权教师。

开发环境需安装 Poppler，将 `pdfinfo` 和 `pdftoppm` 加入 PATH。在 PowerShell 运行下列命令。

```powershell
cd backend
cargo test --locked
$env:JUDGE_DEV='1'
$env:JUDGE_DEMO_AI='1'
cargo run --locked
```

本地调试服务只监听 127.0.0.1:8090。模拟模式返回固定示例题和评分，禁止用于真实考试。生产构建关闭模拟登录和模拟阅卷。

## 模型

`backend/src/ai.rs` 定义三个独立接口。Analysis 生成待核对的试题、答案和分值，Recognition 识别线下答题卡，Grading 按评分标准给出逐题建议。客观题由服务器校验并确定性计分，主观题和扫描卷需要教师复核后出分。

模型密钥只通过最高管理员后台或服务器一次性初始化提供。请勿把任何真实凭据、试卷、名单或数据库提交到仓库。

## 许可

[MIT](LICENSE)
