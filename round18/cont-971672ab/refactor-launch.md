# refactor-launch — `device/launch/src/lib.rs` 第一刀拆分

- Worktree: `/home/zss/wt-refactor-launch`，自 main `3cb5e17f` 新建，分支 `refactor/launch-split`（本 lane 独占；未派生子 agent；未使用 MCP/device 工具）。
- 目标构建目录: `CARGO_TARGET_DIR=/home/zss/.cache/refactor-launch-target`。
- 变更文件（仅本任务）:
  - 新增 `device/launch/src/update_validation.rs`（314 行：23 行模块头/导入 + 291 行逐字迁入的代码）。
  - 修改 `device/launch/src/lib.rs`（8421 → 8135 行）：加 `mod update_validation;` 与一行 `pub use update_validation::{…}` 再导出；删迁入块；根导入收窄 `use std::net::{SocketAddr, TcpStream}` → `use std::net::SocketAddr`（`TcpStream` 迁走后根内无人用）。
  - 本报告 `round18/cont-971672ab/refactor-launch.md`。
- Commit 不 push（hash 见分支 HEAD）。

## 一、内部缝测绘（拆分前 8421 行，按职责组）

按顶层条目与源码内 `// ───` 分节标题切分；行号为拆分前 `lib.rs`。`pub fn` 为该段内 `pub fn` 数，测试为段内 `#[test]` 数。

| 组 | 职责 | 行范围 | 行数 | pub fn | 测试 |
|---|---|---|---:|---:|---:|
| G0 | 文件头、`mod`/`pub use` 装配、根导入 | 1–55 | 55 | 0 | 0 |
| G1 | 编译期密钥常量、`Restore`/`Action`、`RestartBudget` | 56–210 | 155 | 2 | 0 |
| G2 | `Sidecar` 类型与 `SigError` | 211–269 | 59 | 0 | 0 |
| G3 | `Config`、console/mesh 参数解析与持久化 | 270–809 | 540 | 4 | 0 |
| G4 | service/app argv 拼装、`parse_service_args` | 810–918 | 109 | 4 | 0 |
| G5 | sha256/hex、`parse_pubkey`、`verify_signature`、capped 读取与 `load_sidecar` | 919–1089 | 171 | 6 | 0 |
| G6 | 原子文件写辅助（temp sibling、sync_dir、retry）与 `save_sidecar` | 1090–1292 | 203 | 1 | 0 |
| G7 | baseline 代次：`resolve_baseline`/`ensure_baseline`/restore/verify-or-restore、repair log | 1293–2040 | 748 | 15 | 0 |
| G8 | `state.json` 回滚记忆读取 | 2041–2147 | 107 | 4 | 0 |
| G9 | 版本目录与指针：`inspect_version`/`locate_app`/`install_version*` | 2148–2803 | 656 | 14 | 0 |
| G10 | candidate probe（数据目录副本、scratch 端口） | 2804–2979 | 176 | 3 | 0 |
| G11 | flat → versioned 一次性迁移 `migrate_layout` | 2980–3362 | 383 | 1 | 0 |
| G12 | 指针回滚 `roll_back_pointer` + `StartWatch` | 3363–3464 | 102 | 1 | 0 |
| G13 | swap 请求/结果 + install token | 3465–3722 | 258 | 6 | 0 |
| G14 | **staged pair 校验**（`StagedPair`、`validate_staged_update`、`validate_install_version*`、`validate_staged_pair`） | 3723–3829 | 107 | 4 | 0 |
| G15 | **build-bound health probe**（`HealthDocument`/`HealthError`、`parse_health_response`、`probe_health`、`wait_healthy`） | 3830–4023 | 194 | 3 | 0 |
| G16 | 内联测试（`port_text_tests` + 主 `tests` 模块） | 4024–8337 | 4314 | 0 | 155 |
| G17 | 尾部 session/shell（`session_can_start_shell`、`shell_executable`）及其测试 | 8338–8421 | 84 | 2 | 4 |

合计 8421 行。既有先行模块同目录并存：`paths.rs`、`repair_task.rs`、`self_check.rs`（`lib.rs:22-24` 声明并在根再导出），本次沿用同一形态。

## 二、第一刀选择：G14+G15 → `update_validation.rs`

- **为何这一组**：任务建议「update 校验组」。G14 与 G15 是同一件事的两半——候选构建被允许替换运行中 app 前的两个证明：先验 staged pair 的签名+摘要（G14），再由起来的子进程用两份匹配的 `/api/health` 回答自证版本与 pid（G15）。`lib.rs` 文件头第 3 条（swap）正是这个次序。两组之间无其他条目，回边只有 G14→G15 的文档引用，无环。
- **为何不是别的组**：G7（baseline，748 行）与 G9（版本目录，656 行）虽大，但深度互相调用 G5/G6 的辅助（`verify_any_signature`、`is_sha256_hex`、`read_capped`、原子写），第一刀硬切会逼出大量 `pub(crate)` 提升，缝的代价高于收益；G3（540 行）含 mesh 校验与 console 持久化两个话题，内聚次之；G5（crypto 原语 171 行）本身是备选——其私有辅助 `hex_decode`/`is_sha256_hex`/`read_capped` 同时被 G7/G9/G13 使用（`is_sha256_hex` 另在 1358、2456、3278、3509 行，`read_capped` 另在 2306、3526 行），迁走须提升可见性，留作第二刀视密度再判。
- **依赖方向（切前审计）**：G14+G15 只向外依赖根上已 `pub` 的条目——`Sidecar`、`RELEASE_PUBKEY_HEX`、`LAUNCHER_PUBKEY_HEX`、`HEALTH_CONSECUTIVE_PROBES`、`parse_pubkey`、`load_sidecar`、`verify_signature`、`sha256_file`。无一需要新造 `pub(crate)` 缝；新模块以 `use crate::{…}` 单向引用根，根只加 `mod` + `pub use`。
- **迁移方式**：机械截取原 3723–4013 行（G14+G15 至 `wait_healthy` 收尾，含两组 `// ───` 分节标题）逐字写入新文件，前面加 23 行模块头 doc 与导入；未改任何逻辑、签名、文档字句。逐字证据：`git show HEAD:device/launch/src/lib.rs | sed -n '3723,4013p'` 与新文件第 24 行起 `diff` 无输出（VERBATIM_OK，291 行对 291 行）。
- **公共 API 不变**：根再导出全部 11 个公共条目，路径与拆前一致：
  `StagedPair`、`validate_staged_update`、`INSTALL_VERSION_PUBKEYS`、`validate_install_version`、`validate_install_version_with`、`validate_staged_pair`、`HealthDocument`、`HealthError`、`parse_health_response`、`probe_health`、`wait_healthy`。
  仓内消费者核对：`win.rs:44-48` 自 crate 根导入的迁入组名字仅 `validate_install_version`、`validate_staged_update`、`wait_healthy`、`StagedPair`，全在再导出内；集成测试 `tests/installer_upgrade.rs:23` 导入 `validate_install_version_with`，拆后照常编译通过（见下）。根内测试经 `use super::*` 引用迁走的名字不变。
- **未迁测试**：G14/G15 的测试在 G16 主 tests 模块内（`the_staged_check_uses_the_release_key_seam`、`the_upgrade_mode_accepts_the_installers_launcher_signed_pair`、`two_matching_health_answers_prove_the_build`、`health_answers_from_the_wrong_build_never_pass`、`one_health_answer_is_not_two_consecutive_probes` 等），本次不搬以免测试模块与被测模块双动；第二刀若拆 G16 再考虑随迁。测试总数因此天然不变。
- **Windows 目标说明**：本机 Linux 只跑得动纯逻辑半（与 crate 自述一致）；`win.rs` 的 cfg(windows) 编译面未在本机执行，本次以其根导入清单逐名核对收口。未跑 `cargo xwin check`（非本任务验收项）。

## 三、验证（拆前/拆后同命令、同 target 目录）

命令：`cargo test --manifest-path device/Cargo.toml -p summrise-launch`

| 套件 | 拆前 | 拆后 |
|---|---:|---:|
| lib 单元测试 | 171 passed | 171 passed |
| main 单元测试 | 0 | 0 |
| `tests/installer_upgrade.rs` | 13 passed | 13 passed |
| `tests/versioninfo.rs` | 7 passed | 7 passed |
| `tests/windows_lifecycle.rs`（Linux 下 cfg 外） | 0 | 0 |
| doc-tests | 0 | 0 |
| 退出码 | 0 | 0 |

（两边 `test result: ok` 行逐字一致；拆后 lib 171）。

- `cargo fmt --manifest-path device/Cargo.toml -p summrise-launch -- --check` → 退出码 0。
- `cargo clippy --manifest-path device/Cargo.toml -p summrise-launch --all-targets -- -D warnings`（即 CI device job 对本 crate 的那条命令）→ 退出码 0，无警告输出。
- **测试 clippy 历史豁免核查**：`device/launch/src/lib.rs` 与同目录其余源文件均无 `#[allow(clippy::…)]`/`#[allow(...)]` 属性（grep `allow(`/`clippy` 零命中，根 `Cargo.toml`/`launch/Cargo.toml` 无 `[lints]` 段），故不存在「照旧」的历史豁免可继承；本次以 `--all-targets` 全量 `-D warnings` 一次干净为准，无豁免新增。

## 四、后续刀候选（不在本任务范围，仅记录缝）

1. G5 crypto 原语（171 行）：次内聚，但 `is_sha256_hex`/`read_capped` 被 G7/G9/G13 复用，迁时须判 `pub(crate)` 面或连同 `Sidecar`/`SigError`（G2）一起搬。
2. G4 service argv（109 行）：小而净（只依赖 `Config`/`Sidecar`/`paths` 常量），适合顺手第二刀，但价值低于 G5/G7。
3. G7/G9（各 ~700 行）：收益最大、缝最贵，建议在 G5 落地后再切（其签名校验回边收拢到新模块后，G7/G9 只剩文件 IO 与指针事务）。
4. G16 测试（4314 行，占全文件 51%）：按被测组随迁需与生产代码同刀规划，勿单搬测试目录。

verdict: DONE
