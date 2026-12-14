# R1 console http 单体第一刀：installer 组提取

- Worktree: `/home/zss/wt-refactor-http`，分支 `refactor/console-http-split`，自 `main@3d2dbbc9` 建；commit 不 push。
- `CARGO_TARGET_DIR=/home/zss/.cache/refactor-http-target`；全程未用 MCP/device，未派生子任务。
- 对象：`device/console/src/http.rs` 17606 行（733307 字节）。

## 缝地图（拆前测绘）

### 路由（http.rs 内 `.route(...)` 注册 57 条 + 三处既有子装配）

| 前缀 | 条数 | 路由 |
|---|---:|---|
| `/ops/*` | 9 | query/events/capability/heartbeat/frames/replay/frames-pack/health/takeover（已在 `http/ops/` 子模块，http.rs 仅注册） |
| `/workspace*` | 7 | workspace、policy、grants、mesh(handlers 3)、services(+revoke)、shares(+revoke) |
| `/fleet*` | 5 | fleet、:id(DELETE)、:id/name、:id/tools、:id/mesh、:id/connections(表内计 2 条另见下) |
| `/audit*` | 5 | audit、export、source、day、join |
| `/members*`+`/join` | 5 | members、join-codes、:id/role、:id/remove、join |
| `/tokens*` | 3 | tokens(GET/POST)、:id(DELETE)、:id/rotate |
| `/mcp*` | 3 | mcp、mcp/all、mcp/:id |
| `/enroll*` | 2 | enroll、enroll/status |
| `/devices` | 2 | devices(POST 注册)、devices/:id/channel |
| `/installer*` | 2 | installer、installer/download |
| `/journal*` | 2 | journal/read、journal/day |
| 单条 | 12 | health、auth、next、session、logout、mesh、tools、grants、peer/resolve、terminal/:device/:session/stream、activity/shot/:device/:id、denials |

另有：`/principal/assertion`（assertion 子路由）、page crate 路由（`/`、`/app`、`/assets/*`、`/events` 等）、shell 路由（flag 开时）。既有拆分先例：`http/page_host.rs`（131 行）、`http/shell.rs`、`http/ops/mod.rs`（http.rs:73-80 声明区）。

### 职责簇（按顶层 fn/impl/type 与行段计，拆前）

| 簇 | 行段 | 行数 | 顶层 fn | 说明 |
|---|---|---:|---:|---|
| 装配/状态 | 1–743 | 743 | 1（+3 impl） | Console/Inner、`router()` 装配、压缩谓词、常量区 |
| 共享证据+Reply 解读 | 744–1713 | 970 | 13 | RunEvidence、audit facts、`tool_result/run_verdict/thread` 类解读、Inner 方法段 |
| 身份提取器+ApiError+mint | 1714–2202 | 489 | 1（+5 impl） | OperatorSession/MintCaller 提取器、mint_assertion、ApiError |
| 登录/会话/CSRF/cookie | 2203–3555 | 1353 | 34 | authenticate、session、origin/CSRF、cookie、health、not_found；**installer 块（2758–2901）嵌在此段内** |
| 终端工具与流 | 3556–4133 | 578 | 13 | device_tool、terminal_tool、SSE terminal_stream |
| 注册/入网 | 4134–4358 | 225 | 4 | enroll、enroll_status、register_device |
| grant 创建 | 4359–4460 | 102 | 2 | create_grant |
| workspace/成员/peer/共享 | 4461–5601 | 1141 | 31 | workspace 视图/策略/mesh/服务 ACL/共享、peer resolve、members/join |
| token 管理 | 5602–5838 | 237 | 3 | create/rotate/revoke/list token |
| 设备 channel/控制重试 | 5839–6027 | 189 | 4 | device_channel、控制帧重试/epoch 广播 |
| **MCP 代理核心** | 6028–9493 | **3466** | **79** | TxnBook 账本、token scope/mint、proxy_reply、standard_mcp、aggregate_mcp、聚合解析——全文件最大且耦合最密 |
| 设备/舰队/工具目录/mesh | 9494–10374 | 881 | 24 | remove/rename/list devices、tool catalogue、mesh_status、readiness、device_views |
| 审计/日志/journal | 10375–12161 | 1787 | 46 | audit/day/export/source/join、journal read/day、denials、activity shot |
| 测试 | 12162–17606 | 5445 | 118 个 test 属性 | `mod tests` + `mod ops_http_tests` 两模块 |

全文件顶层项 405。耦合判断：MCP 核心与 TxnBook、Inner 方法、token scope 互缠（79 fn、3466 行），不适合第一刀；登录/CSRF 簇是所有路由的横切门（OperatorSession），动它牵全身；`shell`/`page_host` 已示范「子模块只读回父模块 `pub(super)`/私有项」的缝法。

## 首拆内容：installer 组 → `http/installer.rs`

选此组理由：2 条相邻路由、一个选择规则、零反向耦合，是全文件最内聚的自包含块。

迁入 `device/console/src/http/installer.rs`（381 行，含头注与测试模块）：

- 常量 4：`INSTALLER_DIR`、`INSTALLER_PREFIX`、`INSTALLER_SUFFIX`、`MAX_INSTALLER_BYTES`（原 http.rs:92-108），逐字一致。
- 类型与规则：`InstallerFile`、`installer_version`、`newest_installer`、`newest_installer_up_to`（原 2758–2839）。
- 处理函数：`installer_facts`（GET /installer）、`installer_download`（GET /installer/download）（原 2840–2901），仅加 `pub(super)`，函数体逐字一致（签名参数行由 rustfmt 重排为多行，语义不变）。
- 单测 6 个 + `InstallerDir` fixture（原 tests 内 13356–13537，182 行逐字一致，改在 `http::installer::tests` 下，补 `use std::path::PathBuf/Ordering/Duration/UNIX_EPOCH`）。
- 子模块唯一回读父模块三项（只读面）：`AppState::data`（已 `pub(crate)`）、`OperatorSession` 门、`ApiError::not_found("no_installer")`。

`http.rs` 变化仅四处：新增 `mod installer;`（声明区，rustfmt 字母序）；两条路由改指 `installer::installer_facts/download`（路径与方法不变，装配仍由 `router()` 独占）；删迁入块；删随之无用的 `use std::path::PathBuf`。净行数 17606 → 17261（−345）；迁移块逐字比对已验：常量一致、测试一致、处理函数除 `pub(super)` 与 fmt 签名重排外一致。

## 测试计数对比（`cargo test -p summrise-console --manifest-path device/Cargo.toml`）

| 二进制 | 拆前（3d2dbbc9） | 拆后 | 备注 |
|---|---|---|---|
| lib unit | 656 passed | 656 passed | 同数 |
| main unit | 1 passed | 1 passed | 同数 |
| tests/console.rs | 374 passed, **1 failed**, 2 ignored | 374 passed, **1 failed**, 2 ignored | 同数；失败为预存（见下） |
| tests/tokens.rs | （全跑在 console 二进制失败后中断，未跑到） | 17 passed（单独跑） | 拆后单独验证 |
| tests/workspace.rs | （同上未跑到） | 55 passed（单独跑） | 拆后单独验证 |

定向 installer 套件：拆前 `http::tests` 下 6 单测 + integration 4（`the_installer_routes_*`、`with_no_installer_*`、`the_newest_installer_by_mtime_is_the_one_both_routes_answer_with`）；拆后 `http::installer::tests` 下同名 6 单测 + 同 4 integration，10/10 通过，名字仅模块路径变化。

唯一失败 `every_registered_route_path_is_documented`（`tests/console.rs:18867`）拆前即失败、拆后原样失败：路由表含 `/assets/icon-16.png`、`/assets/icon-32.png`（eb58b7d0 新增），而 `docs/CONSOLE-ROUTES.md` 未登记；与本次拆分无关（installer 两条路径在两侧集合中均在）。本次按「行为不变」不顺手改文档，留作单独一刀。

门禁：`cargo fmt -p summrise-console -- --check` 干净；`cargo clippy -p summrise-console --all-targets -- -D warnings` 退出 0。

## 后续拆分序建议

1. **workspace/成员/peer 簇**（1141 行，31 fn）：路由自包含（`/workspace*`、`/members*`、`/join`、`/peer/resolve`），`admin_principal/require_admin/share_peer` 已成组；主要回读 `AppState` 与 workspace 存储。风险低。
2. **审计/journal 簇**（1787 行，46 fn）：`/audit*`、`/journal*`、`/denials`、`/activity/shot` 自成读面；但 `journal_exchange` 走 MCP tagged exchange，先把 exchange 辅助函数以 `pub(super)` 暴露或留父模块再迁视图层。风险中。
3. **舰队/设备/工具/mesh 簇**（881 行，24 fn）：`/fleet*`、`/devices`、`/mesh`、`/tools`；`device_views` 读取 audit day 事实（与簇 2 有边），建议在簇 2 之后。
4. **token 管理 + grant 创建**（339 行，5 fn）：`/tokens*`、`/grants`；回读 Inner 的 tokens 存储与审计缝，面小但与 MCP 核心的 token scope 逻辑同名易混，先立边界再迁。
5. **终端流**（578 行，13 fn）：SSE `terminal_stream` 与 session-scoped txn 缓存互缠，需先定 TxnBook 的 `pub(super)` 面。
6. **登录/会话/CSRF 簇**（1353 行，34 fn）：横切门，最后在叶簇全迁出后动；`OperatorSession` 提取器牵动 shell/page_host 已迁模块，须一并验。
7. **MCP 代理核心**（3466 行，79 fn）压轴，按内部子缝分四刀：TxnBook 账本（6256–6696 区段）→ token scope/mint（7224–7501）→ 聚合解析（8527–8956）→ 三个 handler（proxy_reply/standard_mcp/aggregate_mcp）。每刀前先把 `Inner` 共享方法（1014–1465 段）收为子模块可达面。

verdict: DONE
