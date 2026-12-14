# R1 console http 单体第三刀：审计/journal 组提取

- Worktree: `/home/zss/wt-refactor-http3`，分支 `refactor/console-http-audit`，自当前 `main@4cb79ff8` 建（7fdecf2c 之后，含第二刀 workspace 合入 d5c754a7 与 mcp audit_summary 提取）；commit 不 push。
- `CARGO_TARGET_DIR=/home/zss/.cache/refactor-http3-target`；全程未用 MCP/device，未派生子任务。
- 对象：`device/console/src/http.rs` 16206 行（第二刀后）。

## 测绘（拆前）

审计/journal 簇在文件里是主块加一块嵌在舰队段里的小块，共三段迁入：

- 常量 2：`DEFAULT_LOG_LIMIT`、`MAX_LOG_LIMIT`（原 http.rs:84–89），只被迁入块的 `log_limit` 使用。
- `/audit/day` 小块（原 http.rs:9113–9179，67 行）：`AuditDayQuery`、`DaySummary`、`audit_day`。它嵌在 `list_devices` 与 `DeviceView` 之间；同段的 `RetryView`/`DayView`/`day_view` 是舰队面的（DayView 的 doc 明言「One machine's day as `/fleet` serves it」，由 `device_views` 消费），留在父模块，本刀只迁 `/audit/day` 的三项。
- 主块（原 http.rs:9506–10845，1340 行）：`LogQuery` 起、`list_denials` 止。含审计窗（`AuditQuery`/`AuditWindow`/`AuditRangeView`、`audit_window`/`log_limit`）、三 handler（`list_audit`/`export_audit`/`audit_source`）与 export 辅助（`export_instant`/`export_filename`/`export_device_short`/`insert_audit_header`/`thousands`/`with_sentences`）、join 簇（`JoinQuery`/`audit_join`/`JoinView`/`JoinFacts`/`JoinUnreadable`/`join_traces` 与 `read_journal_join`/`join_refusal`/`join_facts`/`string_array`）、journal 簇（`journal_exchange`/`tag_journal_request`/`journal_send` 两个 txn-failure 映射、`JournalReadQuery`/`JournalDayQuery`/`journal_read`/`journal_day` 及全部 view/facts 与 `ask_journal` 一族）、`activity_shot` 与 `list_denials`。块内顶层项共 62 个（另有 `impl DayCalls` 随块迁）。

路由 9 条注册：`/audit`、`/audit/export`、`/audit/source`、`/audit/day`、`/audit/join`、`/journal/read`、`/journal/day`、`/activity/shot/:device/:id`、`/denials`，与第一刀缝地图审计/journal 簇的建议序第 2 项一致（含簇内的 activity shot 与 denials）。

块外对块内符号的引用只有 `router()` 的 9 个处理函数；父模块 tests 对 62 个迁入符号逐名 grep 为零引用（审计/journal 的集成测试在独立的 `tests/console.rs` 分片里走真实路由，`audit_denials`/`journal`/`join_route`/`fleet_day` 等），故无单测需随迁或改前缀。

缝地图提示的风险点「`journal_exchange` 走 MCP tagged exchange」已核实：`journal_exchange` 实际调用的 exchange 家族辅助（`operator_scope`、`begin_refusal`、`device_txn`、`forget_console_txn`、`request_arguments_mut`、`transaction_gone`）留在父模块，由子模块以 `super::` 导入；`proxy_reply`/`tag_request` 只在 doc 注释中被提及（下述降级处理）。

## 提取内容：审计/journal 组 → `http/audit.rs`

迁入 `device/console/src/http/audit.rs`（1448 行：33 行头注+import，块本体 1415 行含三段之间的 2 个空行）：

- 上述三段逐字迁入，函数体不变；仅加 `pub(super)` 共 16 处：9 个处理函数与出现在签名上的 7 个类型（`AuditDayQuery`、`DaySummary`、`LogQuery`、`AuditQuery`、`JoinQuery`、`JournalReadQuery`、`JournalDayQuery`）——与前两刀的缝法相同。
- 子模块回读父模块的面（只读+既有共享缝）：`AppState`、`OperatorSession` 门、`ApiError`、`LiveToolsError`、`TxnUnavailable`，与设备门（`audit_device_id`/`owned_address`/`unknown_device`）和 exchange 辅助（上列六个）及回复解读（`tool_result`/`tool_text`/`error_code`/`error_message`）。
- 逐字比对：原三段与迁入本体按词元（`[A-Za-z0-9_]+`）比对，剔除 16 处 `pub(super)` 插入后序列完全一致（7369 词元）。唯一例外是 3 处 doc 内链降级为代码 span：`[`tag_request`]`、`[`proxy_reply`]`×2——这两项只在注释中被引用，导入会触发 unused-import；方括号为非词元字符。命名碰撞一处：父模块既有 `use crate::audit::{self, …}` 与新子模块 `mod audit` 冲突（E0255），故去掉 `self`，父模块剩余 7 处 `audit::` 限定名（`AUDIT_MAX_BYTES`×1、`Entry`×4、`Caller`×1、`merge_device_gaps`×1）改走 `crate::audit::` 前缀；子模块内的 `crate::audit::` 限定名本就直达 crate 根，不受影响。

`http.rs` 变化仅装配层：

- 新增 `mod audit;`（声明区）；9 个处理函数在 `router()` 里改指 `audit::*`，路径与方法逐字不变，`router()` 仍独占全部路径注册（routes 文档守卫扫本文件的字面量）。
- 删迁入三段；删随之无用的父模块 import：`WS_AUDIT_DENIED`、`WS_CAPTURE_DENIED`（子模块自带）与 `crate::audit::self`（上列碰撞处置）。
- 净行数 16206 → 14793（−1413）。

fmt：拆后复跑 `cargo fmt` 只触及新文件的 import 换行一处，包内无既有漂移文件被改动。

## 测试计数对比（`cargo test -p summrise-console --manifest-path device/Cargo.toml`，拆前 worktree 内基线，拆后同命令复跑）

| 二进制 | 拆前（4cb79ff8） | 拆后 | 备注 |
|---|---|---|---|
| lib unit | 659 passed | 659 passed | 同数 |
| main unit | 1 passed | 1 passed | 同数 |
| tests/console.rs | 368 passed, 2 ignored | 368 passed, 2 ignored | 同数；含 `audit_denials`/`journal`/`join_route`/`fleet_day` 与 routes_doc 三守卫全过，路由表未变 |
| tests/tokens.rs | 17 passed | 17 passed | 同数 |
| tests/workspace.rs | 55 passed | 55 passed | 同数 |
| doc-tests | 0 passed | 0 passed | 同数 |

两次退出码均 0。门禁：`cargo fmt -p summrise-console -- --check` 干净（EXIT 0）；`cargo clippy -p summrise-console --all-targets -- -D warnings` 退出 0。

## 后续拆分序（不变，承第二刀）

舰队 → token → 终端流 → 登录/CSRF → MCP 压轴。本刀之后 `http.rs` 仍以装配、MCP 核心（最大块）与登录横切门为主；留在父模块的 `DayView`/`day_view` 是舰队面的随行项，舰队刀可整块带走。

verdict: DONE
