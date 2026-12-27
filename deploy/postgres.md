# PostgreSQL 17 部署与恢复

## 连接和权限

业务库为 maggot_judge，应用使用 maggot_judge_app，容器通过 JUDGE_DATABASE_URL 连接内网的 app-db。数据库只接入三个相互隔离的应用网络，主机不发布数据库端口。应用只能读写本库业务表、使用序列和读取迁移标记。IAM 等外部连接保持原有权限。应用启动不建库、不初始化生产表，不会回退到 SQLite。

三个项目共用同一个数据库容器和持久卷。第一次部署在权限 0700 的 /opt/maggot-app-db 中将 app-db.yaml 安装为 compose.yaml，设置 umask 077，使用 openssl rand -hex 32 生成 pg_password 文件并单独保管，执行 docker compose up -d --wait。已有集群不可重建或替换口令文件。主机迁移工具需要 Python 3.11 以上、sqlite3、psycopg 3、Docker Compose 和本地 bridge 访问权限。数据库管理口令不进入业务容器、发布分支或日志。

## 从已验证的 PostgreSQL v1 升级到 v2

本节适用于已运行 PostgreSQL 的 Judge。v2 只调整 Judge 业务库。它增加按题评分队列、版面模型选择和重阅字段，保留原题库、历史复核、模型密文及待处理任务。生产程序只接受 `verified=true` 的 v2。已完成的旧答卷无需补建评分任务，首次重阅时可重新定位本题证据。

1. 备份部署目录的 `current`、`previous`、`channel-head`、服务配置和主密钥。暂停定时更新，在部署目录设置 `pg-hold`，检查没有正在运行的更新。安装匹配版本的 `promote.sh`，执行 `bash promote.sh --stage 完整提交号` 预取 `postgres-v2` 制品。预取命令自行获取 `deploy.lock`，请勿在持有同一锁时执行。
2. 确认暂时没有考试、交卷、批量导入等写入。持有 `deploy.lock`，停止所有旧版 API 和后台进程，保留外部服务配置。使用受限的备份目录和数据库管理账号执行 `pg_dump -Fc -d maggot_judge -f judge-v1.pgdump`。保存角色和权限，先在隔离集群恢复核验。请勿在命令参数中携带口令。
3. 将同一版仓库中的 `deploy/upgrade-parallel.sql` 和 `backend/postgres/002_parallel.sql` 按相对路径放在可访问数据库的管理环境中。以表所有者从仓库根执行下方命令。脚本检查库名、v1 验证标记、角色及应用连接，再在同一事务内执行迁移、授予新表读写及序列使用权、检查任务并更新版本。失败后先排查，勿手工改版本号。

```sh
psql -X --dbname=maggot_judge --file=deploy/upgrade-parallel.sql
```

4. 在部署目录将 `REVISION` 设为已预取的完整提交号并导出，执行 `docker compose run --rm -T --no-deps api --verify-storage`。该命令还会检查队列表的读写权限和自增序列的使用权限，任何检查失败都应先修复再启动。若启用 MinerU，由部署的密钥管理系统向 API 进程注入 `MINERU_API_KEY`，确认管理员已授权试题页出站后再分配任务。可选的并发变量与验证命令见[运行说明](../docs/streaming.md)。
5. 确认无误后运行 `docker compose up -d --pull never --wait`，检查 `/api/health`、登录、管理页和队列。将旧提交号保存到 `previous`，将本次提交号写入 `current`，成功后创建 `releases/$REVISION/postgres-v2`，将 `staged-$REVISION` 的通道提交号写入 `channel-head`。保留 `pg-enabled`，撤下 `pg-hold`，释放部署锁并恢复更新计时器。另做一次 v2 备份。

新服务接收写入后禁止回退 v1 二进制或用 v1 归档覆盖当前库。自动回退只选择带 `postgres-v2` 成功标记的版本。若新服务尚未写入且必须撤回，先隔离现场，恢复到独立库并验证 v1 备份、旧程序和配置一致后再切换。

## 从已有 SQLite 迁移

1. 在部署锁 deploy.lock 下保存 current、previous、原版脚本、compose.yaml 和 service.env。建立 pg-hold 文件，安装新版 promote.sh。确认当前服务继续使用原配置。先用 SQLite 在线备份 API 制作 snapshot.sqlite，单独恢复并检查完整性和外键。Collect 还要复制完整 objects 目录至备份旁。备份和清单只允许管理员读取。
2. 以下操作在 /opt/maggot-app-db 下执行。按仓库相对路径放置 deploy 下的 Python 文件及对应的 `backend/postgres/001_schema.sql` 和 `backend/postgres/002_parallel.sql`。从备份演练，使用 python3 路径/deploy/provision.py rehearse 备份目录。脚本新建隔离库，逐列检查、复制并按类型、字节长度和内容校验每行。重复行、空值、JSON 原文、二进制、旧排序与序列上界都纳入检查。再用 pg_dump 和 pg_restore 将归档恢复至另一空库复验，并在恢复库演练 v2 升级，成功后只清理演练库。
3. 等待正式构建完成，执行 bash promote.sh --stage 完整提交号。在没有进行中的答卷、排队任务或上传时，逐个停止相应的写入服务，确认容器已停止，再复查任务状态。保留完整 data 含 WAL 和 SHM，创建新的只读快照、对象副本和校验清单。切勿复用演练目录。
4. 执行 python3 路径/deploy/provision.py import-stopped 最终备份目录。脚本只允许创建新库。校验失败保留现场，禁止覆盖已有库。成功时生成 final.pgdump、final.json 和受保护的 database.env。归档仍为尚未启用的 v1。恢复验证成功后才在目标库启用标记、应用 v2 迁移，创建应用角色并校验权限。
5. 保留原加密主密钥、OIDC 和第三方库的连接。移除旧数据库路径变量，合并 database.env 到受保护的 service.env。安装新 compose.yaml。使用同一新版本执行 docker compose run --rm -T --no-deps api --verify-storage，检查完成前不启动监听和后台任务。Collect 挂载原 data/objects，Personal OS 使用单独的 pg-runtime 目录暂存加密上传，属主为 65532。
6. 设置 REVISION 为新提交号，执行 docker compose up -d --pull never --wait，检查应用健康、主页、鉴权和业务库连接。更新 current、previous、成功版本兼容标记及发布通道记录。创建 pg-enabled、移走 pg-hold，检查原有 systemd 更新计时器。原始 SQLite 文件保留在容器挂载之外。

## 备份与故障处理

开放新库写入前如失败，可恢复原配置并启动保存的原版本。开放写入后严禁自动切回旧文件库。暂停相关写入，备份当前 PostgreSQL 和附件，再修复程序或使用支持同一 PostgreSQL 结构的版本。每次恢复均先使用隔离库，检查内容和序列。不要把恢复演练库挂到运行中的服务上。

正常备份需保存 PostgreSQL 自定义格式归档、角色与权限、主密钥、服务配置和 Collect 的完整附件目录。附件和数据库要在同一停写窗口内保存。切换前的 final.pgdump 不含后续授权和启用标记，恢复时先按原快照使用 migrate.py verify 复核，再由管理员重新启用标记、运行 v2 迁移和配置角色与授权。切换后另存一份带授权和标记的归档。在受控的独立存储上保留加密副本，定期做恢复演练。不要将数据、连接串或真实密钥提交到仓库。

## 测试

指定 TEST_DATABASE_URL 为可丢弃的本地测试库。安装 psycopg 3 后，运行 python3 deploy/test_migration.py。测试在独立 schema 中构建历史数据，检查多语言文本、二进制、约束、错误数据、重复导入和内容篡改。测试结束回滚该 schema。CI 另在一次性空集群通过 `deploy/test-upgrade.sql` 检查完整的 psql 入口与受限账号读写权限。该测试会创建同名数据库和角色，只能用于独立的空测试集群。
