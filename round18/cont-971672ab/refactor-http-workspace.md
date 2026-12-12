# R1 console http 单体第二刀：workspace 组提取

- Worktree: `/home/zss/wt-refactor-http2`，分支 `refactor/console-http-workspace`，自当前 `main@5fd96f00` 建；commit 不 push。
- `CARGO_TARGET_DIR=/home/zss/.cache/refactor-http2-target`；全程未用 MCP/device，未派生子任务。
- 对象：`device/console/src/http.rs` 17326 行（第一刀后含 P4 默认开与 routes 文档 72 对的 main）。

## 测绘（拆前）

workspace 簇在文件里是一整块连续块：原 http.rs:4281–5416（1136 行），上界是 `list_tokens`，下界是 token 创建块的 doc 注释，正是第一刀缝地图「workspace/成员/peer 簇（1141 行，31 fn）」的同一块（行号因第一刀后已整体前移）。块内顶层项：

- 常量 3：`MAX_WORKSPACE_GRANTS`、`MAX_WORKSPACE_SERVICE_GRANTS`、`MAX_WORKSPACE_SHARES`。
- 线缆视图：`WorkspaceView`/`ServiceGrantView`/`ShareView`、`WorkspaceMeshView`、`MemberView`/`MembersView` 与三个 view 构造器。
- 守卫：`may_administer`/`may_call_services`、`admin_principal`、`require_admin`、`require_operator`。
- 处理函数 16：`read_workspace`、`set_workspace_policy`、`read_workspace_mesh`、`set_workspace_mesh`、`clear_workspace_mesh`、`grant_workspace_device`、`grant_workspace_service`、`revoke_workspace_service`、`share_workspace_service`、`revoke_workspace_share`、`resolve_peer`、`issue_member_join_code`、`join_workspace`、`list_members`、`set_member_role`、`remove_member`。
- peer 门：`PeerCaller` 提取器（`FromRequestParts` 实现）与 `peer_route` 签名路由辅助。
- 请求体 10：`SetPolicy`、`SetMesh`、`GrantDevice`、`ServiceAclRequest`、`ShareRequest`、`ShareRevokeRequest`、`PeerResolve`、`IssueJoinCode`、`JoinWorkspace`、`SetMemberRole`。

路由 14 条注册（16 个方法）：`/workspace`、`/workspace/policy`、`/workspace/grants`、`/workspace/services`、`/workspace/services/revoke`、`/workspace/shares`、`/workspace/shares/revoke`、`/workspace/mesh`(GET/POST/DELETE)、`/peer/resolve`、`/members`、`/members/join-codes`、`/join`、`/members/:id/role`、`/members/:id/remove`。与第一刀缝地图的建议序第 1 项一致：该簇路由自包含，`admin_principal/require_admin/share_peer` 已成组。

块外对块内符号的引用只有六类：`router()` 的 16 个处理函数、token 三 handlers 的 `admin_principal`（`create_token`/`rotate_token`/`revoke_token`）、`terminal_stream`/`create_grant`/`proxy_mcp` 的 `require_operator`、父模块 tests 的 `require_admin`×2 与 `require_operator`×2。块内无 `#[cfg(test)]` 测试（workspace 的集成测试在独立的 `tests/workspace.rs`，走真实路由），故无单测需随迁。

## 提取内容：workspace 组 → `http/workspace.rs`

迁入 `device/console/src/http/workspace.rs`（1184 行：39 行头注+import，块本体 1145 行，其中 +9 行是 rustfmt 对长签名的重排）：

- 上述整块逐字迁入，函数体不变；仅加 `pub(super)` 共 36 处：16 个处理函数、守卫 `admin_principal`/`require_admin`/`require_operator`、出现在签名上的 17 个类型（6 个视图、`PeerCaller`、10 个请求体）——与 installer 的缝法相同。
- 子模块回读父模块的面（只读+既有共享缝）：`AppState` 与 `Inner` 的 workspace 锁/`workspace_write`/成员存储等字段、`OperatorSession` 门、`ApiError`、`AuditFacts` 与 `record`/`record_facts`/`deny`/`refuse_as`、`lock`、`audit_device_id`、`broadcast_epoch`、`live_token`/`TokenRefusal`、`new_session`、`session_cookie`/`secure_cookie`、`sign_in_origin_refused`、`AuthResponse`。三守卫的 `pub(super)` 是因为父模块的 token handlers 与 MCP/终端流仍在调用它们。
- 逐字比对：原块与迁入本体按词元（`[A-Za-z0-9_]+`）比对完全一致（4262 词元），差异仅 `pub(super)` 的 36 处插入与 rustfmt 的签名换行。

`http.rs` 变化仅装配层：

- 新增 `mod workspace;`（声明区，`page_host` 之后）；16 个处理函数在 `router()` 里改指 `workspace::*`，路径与方法逐字不变，`router()` 仍独占全部路径注册（routes 文档守卫扫本文件的字面量，因此注册必须留在这里）。
- 父模块调用点改前缀：`workspace::admin_principal`×3、`workspace::require_operator`×3（非测试）+ tests 内 `workspace::require_admin`×2、`workspace::require_operator`×2。
- 删迁入块；删随之无用的父模块 import：`Member`、`MemberError`、`MeshRecordError`、`PolicyError`、`WorkspacePolicy`、`JoinIssueError`、`JoinRedeemError`、`D2dResolution`、`ServiceName`（剩余用法均为限定名）。父模块 tests 里唯一一处 `Member { … }` 字面量改为限定名 `crate::workspace::Member { … }`。
- 净行数 17326 → 16206（−1120）。

## 顺带 fmt：三文件既有漂移

`cargo fmt -p summrise-console` 在拆后复跑时顺带格式化了包内三个测试文件（`tests/common/mod.rs`、`tests/console/router_resolve.rs`、`tests/console/routes_doc.rs`，共 5 行 import 排序/换行与一处尾空行）。经在干净 main 检出上复跑 `rustfmt --check` 确认：这三处漂移在拆分前即存在（第一刀报告时尚未引入，系其后 integration tests 拆分提交所留），与本次提取无关；为使本任务的 fmt 门干净而一并格式化，纯空白/排序，无语义变化。

## 测试计数对比（`cargo test -p summrise-console --manifest-path device/Cargo.toml`，拆前 worktree 内基线，拆后同命令复跑）

| 二进制 | 拆前（5fd96f00） | 拆后 | 备注 |
|---|---|---|---|
| lib unit | 659 passed | 659 passed | 同数 |
| main unit | 1 passed | 1 passed | 同数 |
| tests/console.rs | 368 passed, 2 ignored | 368 passed, 2 ignored | 同数；含 routes_doc 三守卫（对 routes 文档 72 对的注册路径/方法比对）全过，路由表未变 |
| tests/tokens.rs | 17 passed | 17 passed | 同数 |
| tests/workspace.rs | 55 passed | 55 passed | 同数（workspace 路由的集成面） |
| doc-tests | 0 passed | 0 passed | 同数 |

两次退出码均 0。定向面：`tests/workspace.rs` 的 55 个测试（policy/grants/mesh/services/shares/成员/join/peer）拆后原样全过。

门禁：`cargo fmt -p summrise-console -- --check` 干净（EXIT 0，含上述三文件漂移的格式化）；`cargo clippy -p summrise-console --all-targets -- -D warnings` 退出 0。

## 后续拆分序（不变，承第一刀）

审计/journal → 舰队 → token → 终端流 → 登录/CSRF → MCP 压轴。本刀之后 `http.rs` 仍以装配、MCP 核心（最大块）与登录横切门为主；workspace 簇的三守卫已成 `pub(super)` 面，token 刀可直接以此为界。

verdict: DONE
