# R2-L4 C3-6 streaming 续完报告（round18/cont-971672ab）

- 分支：`feat/cont-c36-streaming`
- 基线：`525440fd`（= `4fbe1ea5` WIP + merge main `8f677b1f`，`entry/mod.rs` 冲突已在该 merge 内解）
- 代码提交：`b4864861` feat(entry): wire WsGate seam over EntryAuth, fix stream budget accounting (C3-6 cont)
- 结论：**可接线部分已接完；其余接线点全部阻塞于 C3-4 streaming 上游（不存在），以文件:行清单收尾，不扩新功能设计。** 四条 C3-6 路由维持矩阵 501 的闭合语义（door 测试断言），不是回归。

## 本车道完成的接线（已提交、已测）

| 项 | 文件:行 | 说明 |
|---|---|---|
| WS 校验 seam 落到真实鉴权 | `device/device/src/entry/auth.rs:423`（`WsGate`）、`:435`（`impl WsAssertionGate`） | 复用 C3-3 已合并的 `EntryAuth::verify(cookie,"GET",path,None)`（`auth.rs:338`），与 cookie 路径同一离线校验；`valid(None)=false`。原为 worktree 未提交改动，本轮正式提交。 |
| WsGate 测试 | `auth.rs` 测试 `the_ws_gate_accepts_only_a_live_assertion` | live 通过 / 无 assertion 拒 / forged 拒 / expired 拒，且 `control.calls()==0`（门永不调上游）。 |
| stream budget 记账修复 | `device/device/src/entry/stream.rs` `Feed::next_event` pop 分支（`inner.bytes.saturating_sub(event.bytes())`） | viewer 读走的字节不再计入 feed 预算；saturating 因同一 chunk 可被多个 viewer pop。原为未提交改动，本轮提交。 |
| SSE 测试槽位 | `stream.rs` 测试 `an_sse_stream_relays_chunks_in_order_and_ends_once` 改用 64-slot feed | 三 chunk 未读即全队列时不触发 lag 路径（lag 本身由 `a_slow_browser_drops_only_its_own_messages` 覆盖）。 |
| fmt | `entry/{auth,stream,ws}.rs` | 清掉 draft 提交时遗留的 fmt drift（`cargo fmt -p summrise-device`，仅此三文件）。 |
| clippy | `auth.rs` `#[allow(dead_code)] impl WsGate` | struct 级 allow 不覆盖 `new`（clippy 首轮逮到），移到 impl 级，语义不变：handler 落地前 seam 不假装在用。 |

接线完成度（对 r48-c3-6-review2 的 ~35% 基线）：

- ✅ fanout 核心库（Feed/Viewer/ViewerCaps/fanout 此前已有）+ 本轮 budget 修复：核心逻辑闭环。
- ✅ WS 升级鉴权 seam：`ws::WsAssertionGate`（`ws.rs:43`）→ 真实 `EntryAuth`（`auth.rs:435`）。
- ❌ handler 层（door 路由挂载、上游 StreamSource 实现）：见下方阻塞清单，本车道不可独立完成。

## 验证（全部在本 worktree 执行）

环境：`CARGO_HOME=/home/zss/.cargo-c2`、`--target-dir /home/zss/wt-cont-c36/target-cont`、`-j 2 --offline`，manifest=`device/Cargo.toml`。

| 命令 | 结果 |
|---|---|
| `cargo test -p summrise-device entry --offline -j 2` | **113 passed; 0 failed**（1551 filtered out；其余 test binary 均为 0，含新增 WsGate 测试） |
| `cargo fmt -p summrise-device -- --check`（提交后应干净） | 已 apply，diff 仅限 `entry/{auth,stream,ws}.rs` |
| `cargo clippy -p summrise-device --offline -j 2 -- -D warnings` | clean |
| `cargo clippy -p summrise-device --offline -j 2 --all-targets -- -D warnings` | clean |

## 剩余接线点（精确清单，全部阻塞于 C3-4 streaming 上游）

C3-6 的四条矩阵路由全部走 `door.rs` 的闭合 501，handler 未挂载：

| 路由 | 矩阵行 | 当前回答 | 挂载点（应改处） |
|---|---|---|---|
| `GET /terminal/:device/:session/stream` | `device/device/src/entry/routes.rs:163`（Target/C3_6） | 501 `entry_not_routed` | `door.rs:69` `public_router` / `:105` `local_router`（仅 Local 类挂载；Target 类无挂载路径） |
| `GET /activity/shot/:device/:id` | `routes.rs:189`（Target/C3_6） | 501 | 同上 |
| `GET /ops/frames` | `routes.rs:196`（Target/C3_6） | 501（`door.rs:624` 测试断言） | 同上；且需 WS upgrade handler |
| `GET /events` | `routes.rs:206`（Control/C3_6） | 501 | 同上；SSE handler |

分发逻辑在 `door.rs:161`（`dispatch`：Control|Target → `NOT_IMPLEMENTED`），测试 `door.rs:859` 断言全体非本地行 501；动路由必须同步动这两处测试预期。

逐项阻塞证据：

1. **无生产 `StreamSource` 实现** — trait 在 `entry/stream.rs:404`，全仓仅测试实现 `stream.rs:494`（ScriptedSource）与 `:509`（SilentSource）。`grep` 确认 `Feed::new`/`fanout(` 在 `entry/stream.rs`、`entry/ws.rs` 之外无生产调用方。
2. **上游无 streaming op** — 协议 `device/protocol/src/lib.rs:239` `EntryCall::OPS` 仅 `auth.exchange`/`auth.refresh`/`http.request`；console 侧分发 `device/console/src/entry.rs:77` 只有 exchange/refresh 两臂，`http.request` 的 S2（`feat/cont-c34-s2` 53985bac）仍 RED、blocked on D-rulings。stream.rs:10-15 与 ws.rs:6-7 的模块注释已明示此依赖。
3. **DoorState 无 stream 状态** — `door.rs:43` 字段只有 page/identity/spki/hosts/proxy/version/started/browser/auth，无 `Feed`/`ViewerCaps`；`entry/mod.rs:168` `serve_entry` 亦不构造。挂 handler 前需先定 feed 生命周期（per-route 单例 vs per-viewer 上游），属设计点，不在本车道授权内。
4. **WS 决策 helper 无生产调用方** — `entry/ws.rs:24` `origin_allowed`、`:49` `upgrade_allowed`、`:67` `client_message`、`:78` `SwitchLimiter`，grep 确认无生产调用；`upgrade_allowed` 的 gate 参数现在可传真实 `WsGate`（`auth.rs:423`），只差 upgrade handler 本身。
5. **`upstream_cursor` 无调用方** — `stream.rs:413`，需 `/events` SSE handler 转发 `Last-Event-ID` 后才有人调。

## 下一步（给 C3-4/C3-6 后续车道）

1. C3-4 落 streaming entry op（protocol OPS + console dispatch + device 侧 `StreamSource` 实现 over console link），解除阻塞 1/2。
2. 在 `door.rs` 为四条 C3_6 路由挂 handler：`/ops/frames` 与 `/terminal/.../stream` 用 `upgrade_allowed(origin_ok, cookie, &WsGate)` 把门（阻塞 4 的最后一环）；`/events` 用 SSE + `upstream_cursor`（阻塞 5）。
3. `DoorState`（`door.rs:43`）加 stream 状态并在 `serve_entry`（`mod.rs:168`）构造；handler 落地后摘掉 `stream.rs:16` / `ws.rs:8` 的 `#![allow(dead_code)]` 与 `auth.rs` WsGate impl 的 allow。
4. 同步 `door.rs:859`/`door.rs:624` 的 501 断言测试为新行为断言。

## Concerns

- `WsGate::valid` 每次校验都走完整 `EntryAuth::verify`（含 replay log 写入面走 nonce 随机 proof）：与 HTTP cookie 路径同语义，但同一 cookie 多次 upgrade 不会被 replay 拒——这是既有 cookie 模型，非本轮引入；handler 落地时若要 per-upgrade 随机性需另议。
- `stream.rs` budget 修复用 `saturating_sub`：多 viewer pop 同一 chunk 时预算只减一次的语义靠 saturating 兜底，单 viewer 场景精确、多 viewer 场景偏保守（预算释放偏慢），与既有 publish 侧「每 chunk 只计一次」对称；如需精确需改 per-viewer 字节账，超出本车道范围。
- `target-cont/` 为本车道构建产物，未提交（untracked），`git status` 干净度以 tracked 文件为准。
