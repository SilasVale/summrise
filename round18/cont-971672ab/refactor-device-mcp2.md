# R18 device mcp.rs 拆分第二刀：分发与执行组提取

- Worktree：`/home/zss/wt-refactor-mcp2`，分支 `refactor/device-mcp-dispatch`，自 `main@3cb5e17f` 建；commit 不 push。
- `CARGO_TARGET_DIR=/home/zss/.cache/refactor-mcp2-target`；全程未用 MCP/device 工具，未派生子任务。
- 对象：`device/device/src/mcp.rs`（第一刀后 11595 行）。本刀代码 commit `5730fb09`（本报告为其后单独 commit，见分支 HEAD）。
- 结论：`mcp.rs` 11595 → 10859 行；新增 `device/device/src/mcp/dispatch.rs` 763 行（搬走 735 行原代码 + 28 行模块头/导入/包装）。

## 本刀内容（缝地图 分发与执行组 = G14+G15+G18，745 行）

按 `refactor-device-mcp.md` 缝地图取「分发与执行」rollup 整组，在当前文件对应行段（第一刀在 2665 行后抽走，本组行号仅头部声明处 +2）：

| 组 | 当前文件行段 | 行数 | 内容 |
|---|---|---:|---|
| G14 | 951–1084 | 134 | `dispatch/handle/handle_acknowledged` |
| G15 | 1085–1625 | 541 | `execute_call` 单方法 |
| G18 | 1843–1902 | 60 | `invoke/dispatch_plugin` |

说明：G15 的 549 是第一刀缝地图的原始计数；当前文件 `execute_call` 为 541 行签名至收尾（1085–1625），组首文档注释计入 G14 段，数字口径差来自缝地图计数日与第一刀后的行移，不影响边界——脚本以内容标记断言边界（`One tool call` 文档、`execute_call` 签名、`resolve_txn` 文档、`invoke`/`dispatch_plugin` 签名、impl 收尾）后整段切取（block1 675 行 + block2 60 行 = 735 行）。

- 新模块：`device/device/src/mcp/dispatch.rs`。两段原代码在一个 `impl DeviceServer { … }` 块中（G14+G15 连同其间空行原样相接，G18 居后），逐字搬移（脚本比对：搬入文本与原块逐字相等，唯一改动见下条可见性）。
- 可见性变更（共 1 处，最小放宽）：`execute_call`：`fn` → `pub(super) fn`。原因：父文件 `impl ServerHandler::call_tool`（原 2017 行）直接调用 `self.execute_call(…)`，私有方法定义在子模块 `mcp::dispatch` 后父模块不可见。组内其他方法无需放宽：`dispatch/handle/handle_acknowledged` 原已 `pub(crate)`，路径经 inherent impl 不变（crate 外调用方 console.rs/mesh.rs/http.rs 与 tests 均以 `DeviceServer` 方法路径调用，零改动）；`invoke` 仅 `execute_call` 调用、`dispatch_plugin` 仅 `invoke` 调用，搬后仍为私有。
- 反向引用无需放宽：子模块是父模块的后代，可见父模块私有项——组内对父文件私有帮手 `alias_target/jsonrpc_result/jsonrpc_error/row_kind_name/token_id_of/record_authorize_call(#[cfg(test)])` 与私有方法 `resolve_txn/admit_txn/audit_denial/audit_begin/audit_end/next_call_id/publish_call_event/plugin_tool_destructive/advertised_tools`、私有字段（`plugins/txns/store/…`）、私有结构体字段（`TxnResolution.counted/carried/policy`）的调用全部原样编译，无一处可见性改动。
- 导入：`dispatch.rs` 自带所需导入（`rmcp::model` 三项、`serde_json`、`summrise_core::{authorize, registry, ApprovalState, Ctx, Decision, Holder, RowKind, Subject, ToolCall, TxnId, TxnPolicy, WORKING_TXN_ARG}`、`summrise_core::grant::CLOCK_SKEW_MS`、`super::{…父类型与帮手…}`、`#[cfg(test)] super::record_authorize_call`）。父文件随之失去仅组内使用者的 7 个导入并已删除：`grant::CLOCK_SKEW_MS` 与 `summrise_core::{authorize, ApprovalState, Ctx, Decision, Subject, ToolCall}`（clippy 首跑以 unused-import 报出，删除后 `--all-targets` 含 tests 编译面复跑干净，证明 tests 经 `super::*` 亦不依赖这 7 个名字）。
- 父文件 `mcp.rs` 改动：删除两段（737 行含 2 空行）+ 新增 1 行 `mod dispatch;` + 上述导入删除（净 +4/-740 行计入 diff stat）。
- 公共路径不变：无再导出新增/删除；`crate::mcp::summarize_args` 等第一刀路径未动；方法路径 `DeviceServer::{dispatch,handle,handle_acknowledged}` 不变（inherent impl 所在模块不进入方法路径）。
- 行为不变依据：纯搬移 + 1 处可见性 + 导入增删，无逻辑改动、无签名改动（除可见性）、无新依赖。`execute_call` 内部未做分解——第一刀报告建议「先分解再分文件」，但 inherent impl 整段搬移使纯搬移可行且风险等同第一刀；方法内分解留作 `dispatch.rs` 内部后续刀（审计行序与签名均可原样保留）。

## 验证（拆分前基线 vs 拆后，同命令同 target）

命令（workdir `device/`）：`CARGO_TARGET_DIR=/home/zss/.cache/refactor-mcp2-target cargo test -p summrise-device`

| | 退出码 | suites | passed | failed | ignored |
|---|---:|---:|---:|---:|---:|
| 拆前基线（main@3cb5e17f） | 0 | 13 | 1867 | 0 | 4 |
| 拆后 | 0 | 13 | 1867 | 0 | 4 |

逐 suite 对数一致：1820(+3 ignored) / 10 / 2(+1) / 3 / 2 / 7 / 5 / 3 / 1 / 6 / 4 / 1 / 3。

- `cargo fmt -p summrise-device -- --check`：拆后 EXIT 0（`cargo fmt` 仅本任务文件，无无关文件被格式化；`git status` 仅 `mcp.rs` + `mcp/dispatch.rs` 两文件）。
- `cargo clippy -p summrise-device --all-targets -- -D warnings`：EXIT 0。首跑失败三项：`summrise_core::CLOCK_SKEW_MS` 不存在（该常在 `summrise_core::grant`，父文件原经 grant 导入——已按原路径在子模块导入）与父文件 7 个 unused import（见上），修正后干净（超出任务要求的 `--all-targets` 强度，含 tests 编译面）。

## 剩余缝与后续序（第一刀报告次序不变，分发与执行组已划掉）

1. G10 body-limit 中间件（53 行）→ `mcp/body_limit.rs`（注意 `http.rs` 的 `crate::mcp::limit_request_body` 路径，父文件再导出）。
2. G27 审计文件存储（322 行）→ `mcp/audit.rs`（须放宽 `write_lock`/`with_cap` 可见性至 `pub(super)`，审计入口 G13 在其后同批搬收益最大）。
3. G19+G26 小件（105 行）→ 并入 `mcp/audit.rs` 或独立 `mcp/call_failure.rs`。
4. G20–G24 注册/广告/schema（281 行）→ `mcp/registry.rs`（`advertised_tools` 的 inherent impl 段可整段搬，如本刀）。
5. G08+G09+G16 事务生命周期（248 行）→ `mcp/txn_lifecycle.rs`；注意其 `resolve_txn/admit_txn` 现被 `dispatch.rs` 的 `execute_call` 以私有方法调用——后代模块调用父模块私有方法恒成立，搬后反向调用（父→子）须逐个 `pub(super)`，共 2 处。
6. G12+G13+G17 `impl DeviceServer` 构造/审计入口段（362 行）→ `mcp/builders.rs` / `mcp/audit.rs`。
7. `dispatch.rs` 内部：`execute_call`（541 行）可按工具类别分支（别名归一/未知工具拒绝/policy 构建/Ask 分支/admit 门/audit begin/invoke 结果三分支）分解为私有帮手——帮手留在同模块零可见性成本 audit 行序不变即可。
8. G03–G06 类型层与 G29 tests：维持第一刀判断（类型层留作门面；tests 随各组同步拆，fixture 先行）。

风险提示：`execute_call` 若后续改名/改签，须同步 `dispatch`（组内）与 `ServerHandler::call_tool`（父文件）两处调用；`pub(super)` 可见面仅父模块，crate 外无感。

verdict: DONE
