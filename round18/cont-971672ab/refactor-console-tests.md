# R2 拆分巨型测试文件：device/console/tests/console.rs

- 分支：`refactor/console-tests-split`（worktree `/home/zss/wt-refactor-tests`，自建 worktree 时的 main `3d2dbbc9` 切出，不 push）
- 代码 commit：`d2af7e28a035398508d08cdc7012ea3458a8770d`（parent 即基线 `3d2dbbc9`）
- 硬约束遵守：生产代码零改动。`git diff 3d2dbbc9..HEAD --name-only` 全部落在 `device/console/tests/` 下（27 个文件，见下方清单），`src/` 与 docs 零改动。
- 构建目录：`CARGO_TARGET_DIR=/home/zss/.cache/refactor-tests-target`；cargo 在 `~/.cargo/bin`（不在默认 PATH）。

## 拆分前文件清单

| 文件 | 行数 | 说明 |
| --- | ---: | --- |
| `device/console/tests/console.rs` | 20428 | 单文件：371 个外层测试 + `mod recovery_gap` 内嵌 6 个测试 + 全部 helper |

同目录既有文件 `tokens.rs`、`workspace.rs`、`fixtures/` 未改动。

## 拆分后文件清单

入口 `device/console/tests/console.rs` 只剩 crate doc 与 mod 声明（56 行）：
`mod common;` 解析到 `tests/common/mod.rs`；每个主题模块以 `#[path = "console/<topic>.rs"]`
指向 `tests/console/` 下的文件（crate 根文件在 `tests/` 下解析子模块，故需显式 path）。

| 文件 | 行数 | 测试数 |
| --- | ---: | ---: |
| `device/console/tests/common/mod.rs` | 1529 | —（共享 helper） |
| `device/console/tests/console/activity_stream.rs` | 734 | 11 |
| `device/console/tests/console/aggregate_tokens.rs` | 1301 | 25 |
| `device/console/tests/console/audit_denials.rs` | 791 | 19 |
| `device/console/tests/console/auth_session.rs` | 144 | 6 |
| `device/console/tests/console/channel_mcp.rs` | 1049 | 22 |
| `device/console/tests/console/client_tokens.rs` | 1771 | 27 |
| `device/console/tests/console/compression.rs` | 299 | 8 |
| `device/console/tests/console/enrollment.rs` | 730 | 24 |
| `device/console/tests/console/fleet_day.rs` | 560 | 9 |
| `device/console/tests/console/grants.rs` | 316 | 9 |
| `device/console/tests/console/join_route.rs` | 450 | 12 |
| `device/console/tests/console/journal.rs` | 815 | 15 |
| `device/console/tests/console/live_catalogue.rs` | 544 | 11 |
| `device/console/tests/console/mesh_broker.rs` | 332 | 6 |
| `device/console/tests/console/presence.rs` | 1056 | 21（含嵌套的 `recovery_gap` 6 个） |
| `device/console/tests/console/revocation.rs` | 358 | 6 |
| `device/console/tests/console/router_resolve.rs` | 809 | 10 |
| `device/console/tests/console/routes_doc.rs` | 975 | 4 |
| `device/console/tests/console/run_audit.rs` | 942 | 18 |
| `device/console/tests/console/rust_shell.rs` | 428 | 8 |
| `device/console/tests/console/services.rs` | 566 | 9 |
| `device/console/tests/console/standard_mcp.rs` | 791 | 22 |
| `device/console/tests/console/terminal_stream.rs` | 774 | 16 |
| `device/console/tests/console/terminal_txns.rs` | 1295 | 17 |
| `device/console/tests/console/web_access.rs` | 1479 | 42 |

## 拆分方法

- 按原文件既有顺序的连续区段聚类为主题（auth/session、enrollment、fleet day、grants、
  presence（含 recovery_gap 内嵌模块原样保留在 presence.rs，`use super::*` 不变）、
  channel/MCP、audit/denials、revocation、services、run audit、web/access（含 installer
  段与 sign-in 段）、mesh broker、standard MCP、aggregate tokens、client tokens、
  live catalogue、join、journal、terminal stream、activity stream、terminal txns、
  routes 文档矩阵、router resolve、compression、rust shell），另有 3 个按名归位：
  `a_grant_shorter_than_a_minute_is_400_and_a_minute_is_fine`→grants、
  `the_official_mcp_client_can_connect`→standard_mcp、`the_console_page_canary`→web_access。
- 共享 helper 抽到 `tests/common/mod.rs`：用使用图谱分类（剥离字符串/注释后的代码标识符
  搜索，helper→helper 引用不动点传播）。被多个主题引用的条目（`Fixture`/`TempDir`/
  `TestServer`/`DeviceSocket` 别名、各常量、`open_channel`、`answer*` 系列、
  `connected_device` 系列等 102 个 chunk）进入 common 并改为 `pub(crate)`
  （含结构体字段与固有 impl 方法）；只被单个主题使用的 helper 留在该主题文件（私有）。
- 测试本体逐字搬移，例外仅两类机械改动：common 中的 `pub(crate)` 可见性；
  7 处 `include_str!` 路径各加一级 `../`（文件深了一层，解析到的目标文件不变：
  `fixtures/access-test-key.pem`、`fixtures/access-test-jwks.json`、
  `docs/CONSOLE-ROUTES.md`、`src/assertion.rs`、`src/http/shell.rs`、`src/http.rs`、
  `console-page/src/lib.rs`）。

## 测试计数对比（拆分前后各一次 `--list`）

命令：`cargo test -p summrise-console --test console -- --list`（工作区根 `device/Cargo.toml`，
target 为上文的 cache 目录），计数方式 `grep -c ': test$'`：

- 拆分前：**377**
- 拆分后：**377**

另按测试名末段做集合对比：377=377，missing=[]、extra=[]、无重名。
（拆分后全名多了主题模块前缀，如 `presence::recovery_gap::…`，计数与集合一致。）

## 验证

- `cargo fmt -p summrise-console -- --check` → exit 0（已对拆分文件跑过 `cargo fmt`）。
- `cargo clippy -p summrise-console --all-targets -- -D warnings` → exit 0，无警告输出。
- 完整套件 `cargo test -p summrise-console --test console`（拆分后）：
  `374 passed; 1 failed; 2 ignored`，14.73s。
  - 唯一失败 `routes_doc::every_registered_route_path_is_documented`：注册路径集合含
    `/assets/icon-16.png`、`/assets/icon-32.png`，而 `docs/CONSOLE-ROUTES.md` 未登记。
    已在 pristine main 上单跑取证（`cargo test … -- every_registered_route_path_is_documented`
    → `0 passed; 1 failed`），为基线既有失败、非本次拆分引入（本分支未改 docs 与生产代码，
    测试读取的 include 目标文件不变）。修复需改 docs 或生产路径登记，超出本任务范围，建议单开任务。
  - 2 个 ignored 为原有 manual canary，本次保持不变。

## 基线说明

- 拆分基线 = 建 worktree 时 main `3d2dbbc9`（按任务书「以你建 worktree 时的 main 为准」）。
- 作业期间 main 前进到 `74584035`；新 main 未触及 `device/console/tests/console.rs`
  （触及了 `device/console/src/http.rs`、`docs/CONSOLE-ROUTES.md` 共 2 行等），
  整合时请以新 main 复跑 routes_doc 相关测试确认上述既有失败的现状。

## 未做

- 未 push；未改任何生产代码、docs、`tokens.rs`/`workspace.rs`。
- 未修复 `every_registered_route_path_is_documented` 的既有失败（见上）。

verdict: DONE
