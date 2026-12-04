# M1 集成 + 挂载 round2 — evidence (`task-599`)

Owner `integrator-m1` · worktree `/tmp/integrate-m1-round2` · branch `integrate/m1-round2` · base/fresh worktree off green main `fb25c40df691e5b25250db0fb4405e41212684da`.

## 1. 前置（API 实测，通过）

`GET /repos/SilasVale/summrise/commits/main` → `fb25c40d…`（`ci(acceptance): stabilize the browser gate startup path`，parent `b7057378`）= 最新 main，无更新者。
`GET /repos/.../actions/runs/47415907025` → `name=ci`, `path=.github/workflows/ci.yml`, `head_sha=fb25c40d…`, `run_attempt=1`, `previous_attempt_url=null`, `status=completed`, **`conclusion=success`**（run 672，20:10:44→20:23:41Z）。前置满足，可以工作。

## 2. Commit mapping

| 来源 | 本分支 | 内容 |
|---|---|---|
| M1-T1 `b190efcc` | `dd8c6eb5` (`feat(ops): cdp screencast frame channel`) | `device/device/src/browse/ops_frames.rs` + `browse/mod.rs` 注册 + `device/console/src/ops/frames.rs` + T1 evidence；无冲突 |
| M1-T2 `e986c2ea` | `b9f35ee8` (`feat(console): live browser viewport and takeover card`) | 4 组件 + 4 DOM 测试文件；无冲突 |
| 集成/挂载 | 本工作区（提交见下） | `frame.ts` / `useFrameStream.ts` + 2 个新测试文件 + 6 个既有文件的挂载改动 + 重建 dist + 本证据 |

`git diff --check`：exit 0，无空白错误。

## 3. 挂载/接线 diff（关键事实）

- **Flag 门**：`OpsWorkspace` 调用 `opsStreamEnabled()`（approved 语义：仅显式 `on`/host override 开启；unset/`off`/`shadow`/`0` 全部保持 off）。off 时所有新 props 为 `undefined`/`m1Mounted=false`，legacy DOM 树逐节点不变；新测试 `OpsWorkspace.m1.test.tsx` 断言 off 时不出现 `[data-viewport-state]` / `[data-frame-status]` / `.ops-takeover-card`、且 legacy `.ops-frame-link` 与 `[data-takeover-seam]` 仍在。注意 bundle 因引入组件而变大；“字节不变”指 off 的渲染 DOM，不指 bundle 大小。
- **a) 四组件挂载**：`BrowserViewport`（含其内部调用的 `StallHint`）挂到 `ArtifactPane`(≥640) 与 `ArtifactSheet`(390) 的新增 `viewport` slot；`FrameAnchorTarget` 挂到两者新增的 `anchor` slot；`FrameAnchor` 在 flag-on 时替换 `TypedCard` 的内联 frame link；`TakeoverActions` 在 flag-on 时替换 browser 卡的 legacy takeover seam。`Timeline`/`ArtifactPane`/`ArtifactSheet`/`TypedCard` 只加默认关闭的 props。
- **b) 帧链与 generation 守卫**：新 `frame.ts` 把 T1 的 `/ops/frames` JSON（`{frame:{frame_id,ts,gen,w,h,codec,bytes,data},transport,degraded,empty_state}`）经 T2 `adaptFrameMessage` 归一化，**显式调用 `isCurrentGeneration(frame, currentGen)`**，旧 generation 帧直接丢弃；`useFrameStream` 把结果喂给 `BrowserViewport`。`frame.test.ts` 用假 WebSocket 端到端证明：gen7 收、gen6 丢、`E6` 空态、socket 只关一次。图像 `src` 只由真实 wire `data`（jpeg/base64）经 object URL 生成，h264/红帧不发伪像素；fps/bandwidth 只由真实到达时间/字节计算。
- **c) takeover 诚实性**：`request.target` 只能来自真实事件 `frame_id`；`wired = wired && onTakeover`（真实后端 seam），receipt 只从 `OpsWorkspace.receipts`（真实后端映射）读取。无后端时按钮 disabled、显示 not-wired；点击后无 receipt 时显示 `Receipt pending · not wired`；没有 audited receipt 绝不出现审计行/控制声明。测试分别覆盖 inert、真实 receipt 绑定、真实回调转发。
- 诚实边界：device 上游 CDP feed 仍需真实设备/Chrome，本轮只接通“relay → adapter → 渲染”的客户端代码路径；无假 live/假测量/假 receipt。

## 4. Gates（串行；日志 `/tmp/m1-gates-round2/`）

| Gate | 命令 | 结果 |
|---|---|---|
| device browse/ops | `cargo test --offline --manifest-path device/Cargo.toml -p summrise-device browse::` | rc=0，39 passed |
| console ops | `... -p summrise-console ops::` | rc=0，38 passed |
| M0 router 1 | `... real_router_resumes_only_the_requested_device` | rc=0，1 passed |
| M0 router 2 | `... stubs_keep_route_semantics_without_frame_bytes` | rc=0，1 passed |
| fmt | `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | rc=0 |
| clippy | `cargo clippy --offline ... -p summrise-device -p summrise-console --all-targets -- -D warnings` | rc=0 |
| web suite | `cd device/console/web && npm test` | rc=0，107 files / 2033 tests passed |
| typecheck | `npm run typecheck` | rc=0 |
| build / dist | `npm run build` | rc=0，`dist/index.html` 1,251.53 kB，已重建（50+ / 34-） |
| dist freshness | `./scripts/build-web.sh --check` | 提交前 rc=1（dist 未提交，预期）；提交后复验 |
| activity | `node --test scripts/device-activity.test.mjs` | rc=0，14 pass |
| a11y unit | `node --test scripts/device-ui-a11y.test.mjs` | 首次 rc=1（3×“Chromium did not publish its owned debugging port”，系统 Chrome `/usr/bin/google-chrome` 在本机坏）；`CHROME=<CfT159>` + `--lock a11y` 有界重试 rc=0，25 pass / 0 fail |
| a11y lib | `node scripts/device-ui-a11y.mjs` | rc=0（库模块，无 CLI 断言） |
| panel pages | `SUMMRISE_PANEL_DIR=... cargo test --offline ... -- --ignored render_panel_for_review` | rc=0，生成 6 pages |
| layout | `node scripts/layout-gate.mjs <pages> 390 1280` | 首次 rc=2（同一系统 Chrome 启动失败）；CfT + `--lock a11y` rc=0，**6 pages × 390/1280 → 0 failures** |

所有 cargo 门 `CARGO_BUILD_JOBS=1 nice -n 10 --offline`；Chrome 门经 `scripts/gate-resource-guard.sh --lock a11y` 串行，一次只跑一个。重试只针对已确认的浏览器启动基础设施故障，未重试任何产品断言失败。

## 5. Push / CI

（push 后补记：新 SHA、远端 API 校验、ci.yml attempt-1 run id / attempt / conclusion / failed step。不 rerun，不二次 push，不 tag。）
