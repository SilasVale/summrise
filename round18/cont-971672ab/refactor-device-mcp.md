# R18 device mcp.rs 单体缝映射与第一刀：审计摘要组提取

- Worktree：`/home/zss/wt-refactor-mcp`，分支 `refactor/device-mcp-split`，自 `main@5fd96f00` 建；commit 不 push。
- `CARGO_TARGET_DIR=/home/zss/.cache/refactor-mcp-target`；全程未用 MCP/device 工具，未派生子任务。
- 对象：`device/device/src/mcp.rs` 拆前 11897 行。第一刀 commit `6aa8c8fc`（本报告为其后单独 commit，见分支 HEAD）。
- 结论：`mcp.rs` 11897 → 11595 行；新增 `device/device/src/mcp/audit_summary.rs` 319 行（搬走 308 行原代码 + 11 行模块头）。

## 缝地图（拆前测绘，连续行段划分，总和 11897）

按顶层 item（fn/struct/enum/impl/mod/const/use）边界切分，行段连续无缝、无重叠，逐项计数后加总校验 = 11897。组首文档注释归入其所属块（见第一刀备注）。

| 组 | 行段 | 行数 | 内容 |
|---|---|---:|---|
| G01 | 1–55 | 55 | 模块头文档 + imports |
| G02 | 56–86 | 31 | 上限常量 `BASE64/MAX_FILE_BYTES/MAX_BODY_BYTES/AUDIT_MAX_BYTES/TXN_IDLE_REASON/MAX_AUDIT_TOOL_BYTES` |
| G03 | 87–149 | 63 | 核心类型 `DeviceServer/Call/TxnResolution/Answer` |
| G04 | 150–208 | 59 | `Caller/Arrival` 枚举 + `impl Arrival` |
| G05 | 209–296 | 88 | `impl Caller`（holder/arrival/peer/trace/subject） |
| G06 | 297–343 | 47 | `token_id_of/row_kind_name/ServiceWithRegistries` |
| G07 | 344–472 | 129 | `service_with_terminal[_and_baselines]` 服务装配 + revocation pin |
| G08 | 473–532 | 60 | txn reaper：`spawn_txn_reaper/close_browser_session_on_end/reap_idle` |
| G09 | 533–572 | 40 | `record_owner_abort` |
| G10 | 573–625 | 53 | body-limit 中间件 `limit_request_body/payload_too_large/session_required` |
| G11 | 626–647 | 22 | `authorize_calls` 测试计数器（3 个 `#[cfg(test)]` fn） |
| G12 | 648–824 | 177 | `impl DeviceServer` 前段：`new/new_with_plugins` + 全部 `with_*` builders 与 getter（共 35 方法中的构造/访问段） |
| G13 | 825–948 | 124 | `impl DeviceServer` 审计写入：`audit_begin/publish_call_event/audit_end/next_call_id/audit_refused` |
| G14 | 949–1077 | 129 | `dispatch/handle/handle_acknowledged` |
| G15 | 1078–1626 | 549 | `execute_call` 单方法（全文件最大单方法） |
| G16 | 1627–1774 | 148 | `resolve_txn/admit_txn` |
| G17 | 1775–1835 | 61 | `audit_denial` |
| G18 | 1836–1902 | 67 | `invoke/dispatch_plugin` |
| G19 | 1903–1967 | 65 | `CallFailure` + `jsonrpc_result/error` |
| G20 | 1968–2030 | 63 | `impl ServerHandler`：`get_info/list_tools/call_tool` |
| G21 | 2031–2080 | 50 | `alias_target/registry_tools` |
| G22 | 2081–2142 | 62 | `advertised_tools/plugin_tool_destructive` |
| G23 | 2143–2184 | 42 | `input_schema/with_working_txn_arg`（含 `TXN_ARG_DESCRIPTION`） |
| G24 | 2185–2248 | 64 | `ToolError` + `parse` |
| G25 | 2249–2302 | 54 | `mod refusal_tests`（1 个 test） |
| G26 | 2303–2342 | 40 | `named_field` |
| G27 | 2343–2664 | 322 | 审计文件存储：`AuditBegin/AuditEnd/Audit` + `impl Audit`（begin/end/append_line/rotate_if_needed 等 11 方法） |
| G28 | 2665–2966 | 302 | 审计摘要/脱敏：`summarize_args/scrub_*/end_line_*/summarize_outcome/cap_chars/audit_tool/forward_list_keys` ★第一刀 |
| G29 | 2967–11897 | 8931 | `mod tests`（141 个 `#[test]` + Device/Client fixture helpers；全文件共 142 个 `#[test]`，含 G25 的 1 个） |
| 合计 | 1–11897 | 11897 | 非测试代码 2966 行（1–2966），tests 8931 行（75.1%） |

### 职责维度的 rollup（非测试 2966 行）

| 职责 | 行数 | 组成 |
|---|---:|---|
| 头/imports | 55 | G01 |
| 类型与状态 | 288 | G02–G06（常量/核心类型/Caller） |
| 构造与装配 | 306 | G07+G12 |
| 事务生命周期 | 248 | G08+G09+G16 |
| 分发与执行 | 745 | G14+G15+G18 |
| 策略拒绝与审计行 | 126 | G17+G19 |
| 审计写入（begin/end/refused 入口） | 124 | G13 |
| 审计文件存储 | 322 | G27 |
| 审计摘要脱敏 | 302 | G28 |
| 传输/注册/广告/schema | 374 | G10+G20–G24+G26 |
| 计数器与 refusal_tests | 76 | G11+G25 |

结构事实：顶层 item 约 75 个；三段 `impl DeviceServer`（648–1902 共 1255 行/35 方法、2081–2142 的 advertised_tools 段）与一段 `impl ServerHandler`（1968–2030）散布在注册/分发代码之间；`execute_call` 单方法 549 行是内部最大的不可分点。

## 第一刀的选择理由（耦合证据，非猜测）

候选组逐个核了跨组引用（全 crate grep 计数）：

- **G28 审计摘要/脱敏（选中）**：纯函数——入参只有 `tool: &str`、`&Map<String,Value>`、`text: &str`，无 `self`、无 I/O、无共享状态。组内私有帮手 `scrub_browser_url/scrub_write_path/scrub_command/cap_chars/end_line_verdict/run_id_of/summarize_outcome` 在组外引用数均为 0（仅定义 + 组内调用，另有两处注释提及名字），搬走后可原样保持私有，零可见性放宽。对外只有两个 `pub(crate)` 入口：`summarize_args`（组内调用点 1100 一处；crate 外 `panel_workspace.rs:2076,2483`、`activity.rs:6244` 以 `crate::mcp::summarize_args` 调用；tests 以 `super::summarize_args` 调用多处）、`end_line_facts`（组内调用点 1454 一处）。唯一组外常量依赖 `MAX_AUDIT_TOOL_BYTES`（G02，定义留在父文件，仅 `audit_tool` 使用），子模块以 `use super::MAX_AUDIT_TOOL_BYTES;` 引入即可。
- G27 审计文件存储（322 行，次优但没选）：`Audit::write_lock` 被父文件 `new_with_plugins`（689）与 tests（7277）调用、`Audit::with_cap` 被 tests（7910）调用，现均为私有方法，搬走必须放宽 2 处可见性；`Audit` 字段/方法面比 G28 宽。
- G10 body-limit（53 行）：最内聚但太小，且 `limit_request_body` 被 `http.rs` 以 `crate::mcp::limit_request_body` 调用、要动跨文件路径，收益/风险比低于 G28。
- G15 `execute_call`（549 行）：单方法，没有内部缝可切而不改签名；必须先做方法内分解，风险最高，放最后。
- G20–G24 注册/广告：`list_tools/advertised_tools` 是 `DeviceServer` 方法，与 `self` 字段、`registry_tools()`、capabilities 注册表强耦合。

## 第一刀内容（commit `6aa8c8fc`）

- 新模块：`device/device/src/mcp/audit_summary.rs`（319 行）。原 2665–2965 的代码连同组首注释（2658–2664：`audit_tool` 的 `// At most…` 说明 + `ARGS_SUMMARY_MAX` 文档）共 308 行逐字搬入（脚本比对：模块头之后的内容与原块逐字相等，仅两处可见性变更）。若漏搬组首注释，父文件会残留一段悬空 `///` 贴在 `mod tests` 上——已一并搬入，无悬空注释。
- 可见性变更（共 3 处，全部最小放宽）：
  1. `audit_tool`：`fn` → `pub(super) fn`（父文件 `impl Audit` 的 begin 两处调用，2517/2545）。
  2. `forward_list_keys[#[cfg(test)]]`：`fn` → `pub(super) fn`（tests 经父文件再导出导入）。首跑 clippy 在此报 E0603 私有函数不可导入，据此修正。
  3. `EndLineFacts` 的父级再导出被 clippy 以 unused-import 拒绝后删除：全仓 grep 确认没有任何调用方命名该类型（仅组内定义与构造），`end_line_facts` 的返回字段在父文件直接读取即可；类型本身在子模块保持 `pub(crate)`。
- 父文件 `mcp.rs` 仅 +7 行声明区：`mod audit_summary;`、`use audit_summary::audit_tool;`、`#[cfg(test)] use audit_summary::forward_list_keys;`、`pub(crate) use audit_summary::{end_line_facts, summarize_args};`。既有路径 `crate::mcp::summarize_args`、`super::summarize_args`（tests）、`super::forward_list_keys`（tests 导入表）全部不变；`MAX_AUDIT_TOOL_BYTES` 仍在父文件，子模块以 `use super::…` 引用（`impl Audit` 中 [`MAX_AUDIT_TOOL_BYTES`] 文档链接因此仍有效）。
- 行为不变依据：纯搬移 + 路径再导出，无逻辑改动、无签名改动、无新依赖（子模块仅用 `serde_json::Value` 与父常量；`reqwest::Url` 原为全限定路径，保持不变）。

## 验证（拆分前基线 vs 拆分后，同命令同 target）

命令（workdir `device/`）：`CARGO_TARGET_DIR=/home/zss/.cache/refactor-mcp-target cargo test -p summrise-device`

| | 退出码 | suites | passed | failed | ignored |
|---|---:|---:|---:|---:|---:|
| 拆前基线 | 0 | 13 | 1867 | 0 | 4 |
| 拆后 | 0 | 13 | 1867 | 0 | 4 |

逐 suite 对数一致：1820(+3 ignored) / 10 / 2(+1) / 3 / 2 / 7 / 5 / 3 / 1 / 6 / 4 / 1 / 3。

- `cargo fmt -p summrise-device -- --check`：拆后 EXIT 0（仅本任务触及的 import 排序由 fmt 修正，无无关文件被格式化）。
- `cargo clippy -p summrise-device --all-targets -- -D warnings`：EXIT 0。首跑失败两项即上文 E0603（`forward_list_keys` 私有）与 unused import（`EndLineFacts` 再导出），修正后干净——这是超出任务要求的 `--all-targets` 强度（含 tests 编译面）。

## 后续拆分序（按耦合递增排，仍只提建议、本轮不做）

1. **G10 body-limit 中间件（53 行）→ `mcp/body_limit.rs`**：`limit_request_body/payload_too_large/session_required`；注意 `http.rs` 用 `crate::mcp::limit_request_body`，须在父文件 `pub(crate)` 再导出保路径；`session_required` 组外同名引用多（core/console/txn 各有同名物），搬时逐个核路径。
2. **G27 审计文件存储（322 行）→ `mcp/audit.rs`**：`AuditBegin/AuditEnd/Audit` + `impl Audit`；须放宽 `write_lock`（父文件 689、tests 7277）与 `with_cap`（tests 7910）的可见性（`pub(super)` 或 `pub(crate)`，取前者）；`Audit::new/begin/end/next_id/record_entry_route/begin_traced/begin_refused` 已有 `pub(crate)`，路径不变。
3. **G19+G26 小件（105 行）→ 并入 `mcp/audit.rs` 或独立 `mcp/call_failure.rs`**：`CallFailure` + jsonrpc 两函数 + `named_field`；注意 `named_field` 与 `parse`（G24）的错误面关系，宜与第 4 步同批核。
4. **G20–G24 注册/广告/schema（281 行）→ `mcp/registry.rs`**：`ServerHandler` impl、`alias_target/registry_tools`、`advertised_tools`（注意它是 `impl DeviceServer` 的一段 inherent impl——inherent impl 可放在同 crate 任意模块的文件里，搬 `impl DeviceServer { advertised_tools… }` 块即可）、`input_schema/with_working_txn_arg`、`ToolError/parse`；此批与 capabilities 注册表的耦合在 `registry_tools/advertised_tools`，其余为纯 schema 变换。
5. **G08+G09+G16 事务生命周期（248 行）→ `mcp/txn_lifecycle.rs`**：reaper spawn/reap 与 `resolve_txn/admit_txn/record_owner_abort`；函数签名带 `&Audit/&Receipt/&DeviceServer` 等父类型引用，子模块以 `super::` 引用父类型即可，但须逐个核 `pub(crate)` 面。
6. **G12+G13+G17 `impl DeviceServer` 构造/审计入口段（362 行）→ `mcp/builders.rs` / 并入 `audit.rs` 的对应 impl 段**：inherent impl 块整段搬移；G13 的 `audit_begin/audit_end/audit_refused` 调用第一刀的 `summarize_args/audit_tool` 与第二步的 `Audit`，在第 2 步之后做可减少路径改动。
7. **G03–G06 类型层（288 行）：不建议单独搬**——`DeviceServer` 结构体是所有 impl 的锚，留在 `mcp.rs` 作门面；如需搬，`Caller/Arrival` 一组（147 行）可独立成 `mcp/caller.rs`，但要同步 `super::` 引用面（http.rs/mesh.rs 经 `crate::mcp::Caller` 等路径），收益低、面大。
8. **G14+G15+G18 分发执行（745 行）：最后**，且须先分解 `execute_call`（549 行单方法）内部按工具类别的分支为独立小函数（保持行为与审计行序不变），再谈分文件；这是全文件风险最高的点。
9. **G29 tests（8931 行）：随各组搬移同步拆**——摘要专用 tests（`a_command_summary_replaces_credentials…`、`browser_url_summary_*`、`files_write_summary_*` 等约 10 个）可直接进 `audit_summary.rs` 的 `#[cfg(test)] mod tests`，但 fixture helpers（Device/Client，约 3005–3331）被全部 tests 共用，须先抽到 `mcp/tests_fixture` 或保留在父 `mod tests` 并让子模块 tests 以 `super::super::` 引用——顺序上放在第 2 步之后、其余各步之前更划算。

风险提示：`crate::mcp::summarize_args` 有 crate 外调用方（`panel_workspace.rs`、`activity.rs` 及其 tests），后续任何涉及 G28 路径的再变更必须保此路径或同步改三处调用点并跑 panel/activity 的定向 tests。

verdict: DONE
