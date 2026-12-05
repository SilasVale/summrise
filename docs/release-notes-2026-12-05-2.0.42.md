# 2.0.42 发布记录（2026-12-05，最终事实）

本文件记录 v2.0.42 的发布事实与部署真相；每项均来自 GitHub API、设备实测或证据文件。发布源是
`origin/main` = **`be3b2697ae81b0bf76f68648e8304fdd1d430153`**（annotated `v2.0.42` tag object
`619ceb11964f370cbd9372188e676a33684937a2` → peeled `be3b2697`）。这是首个把 M0 T1–T6 与 M1 T1–T2
纳入 tag 树的版本；两项 AI Ops 能力受 `SUMMRISE_OPS_STREAM` 控制，**默认关闭**，本记录不声称其在运行时已启用。
前序版本见 [2.0.41 发布记录](release-notes-2026-12-04-2.0.41.md)；总索引见 [RELEASE.md](RELEASE.md)。

## 1. 发布事实（实测）

| 项目 | 最终值 |
|---|---|
| source / tag | `main` `be3b2697ae81b0bf76f68648e8304fdd1d430153`；annotated `v2.0.42` tag object `619ceb11964f370cbd9372188e676a33684937a2`，peeled `be3b2697ae81b0bf76f68648e8304fdd1d430153`（message `Summrise 2.0.42`，tagger SilasVale，2026-12-04T22:50:08Z）。`git push origin refs/tags/v2.0.42` 一次成功；relay 复核 `Everything up-to-date`，无重复 push |
| CI | ci.yml run `47439722773` attempt **1** `completed/success`，head_sha `be3b2697`，push/main 事件；发布窗口内 main 冻结未漂移 |
| installer | installer.yml run `47441671747` attempt **1** success（ref `v2.0.42`，head_sha `be3b2697`）；job `145420712733` 步骤 1–22 与 post 全绿。step 13 `prepare browser pack` 成功（CfT 158.0.8120.0，zip `1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736` / 129,166,143 B）；step 20 `actual setup bytes: 187174165`；step 21 authority gate 成功（`AUTHORITY: checkout/main/tag/CI/installer/inventory agree for be3b2697…`） |
| draft / 发布 | GitHub release `469818338`，`tag_name=v2.0.42`，`draft=true`，**16/16 assets uploaded**；finalize 后 `publish.json` `{"draft":false,"id":469818338}` |
| finalize | `release-2.0.42-finalize.md` 显式 `state: PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`，`pointer_last=true`。一次 `--phase draft` → `DRAFT_VERIFIED`，一次 `--phase finalize` → `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`；**一次干净 finalize，无 Refusal、无重试、无需 staging 恢复**。config sha256 `7932928d5e001622a019a8d8e1685e8141dd86009ebaaab09f84a350013ec73c`（`--check-mapping` 通过），HOLD smoke 16 资产 PASS 且 `HOLD/executed=false`，公共资产 15 web + 1 API fallback（已记录的合法路径） |
| 公共指针 | `release-2.0.42-canary.json` HTTP 200、**605 B**，version `2.0.42`、channel `canary`，raw sha256 **`4b25fdc609e527226f3641b4947f4edd504172b3a064ae5bab4e40f933c6660a`**，`issuedAtMs=1796425612638`（23:06:52Z）；上一版 2.0.41 的 `3cc8539f39852b69f3269ba97fc580f436776afa33417f3fb7b650bba08dd146` 经 finalize CAS 推进，未手改；两次 GET 字节一致 |
| 16 leaves | `/installers/releases/v2.0.42/canary/` **16/16 HTTP 200**，size/sha256 与 config、`SHA256SUMS` 逐项一致（`SHA256SUMS` 1,405 B；`READY` 65 B = `sha256(SHA256SUMS)` = `b0066a48…6cc166`） |
| 关键资产 | setup `b3f89023caf669ebc65325f512e3785fe32010be25b949d8f4daf170344f93d0` / **187,174,165 B**（含受管 pack）；device exe `c6bef6719f12dc918a1af858e96df4bb269072ecef88205f1de1848c80d931da` / 26,105,344 B；console exe `445c8beaec6edaaf2b56df124880f7de40f45ed9be469b9721107c12282a62a6` / 9,005,056 B |
| 部署 / 判据 | console 与两台设备均 2.0.42（previous 2.0.41）；**84T 的 pack-delivery-on-update 真机测试 FAIL**（版本转换有效但 pack 未重装）；发布后验证合计 **5 PASS / 0 FAIL / 1 UNVERIFIED**（该项未获通过判据）。详见 §3 |

## 2. tag 树内实际交付（v2.0.42 / `be3b2697` 已核实）

- **M0 T1–T6**：AI Ops 事件 / Timeline / typed cards / panel parity 的完整链路，随本版首次进入 tag 树。
- **M1 T1–T2**：frame channel / viewport / takeover 集成，随本版进入 tag 树；与 M0 一样位于 `SUMMRISE_OPS_STREAM` 之后，**默认 off**。本次发布不证明任何 AI Ops 运行时能力已启用。
- **browse P1**：继承 2.0.41 的 Rust CDP broker、安全/限额/adapter 契约；默认 `SUMMRISE_BROWSE_BROKER=off`，分阶段 rollout。
- **update pack 交付（方案 B）**：版本更新携带受管 headless-shell pack 的代码在 tag 树内（CfT 158.0.8120.0 / `1bdd1b02…` / 129,166,143 B，已编译进 setup 并在 187,174,165 B 的 setup 中核验）；**真机交付结果见 §3.1，不得据代码存在推断通过**。
- **panel / a11y gates**：panel 390 / 菜单修复与 a11y unit、rendered light/dark 语义 gates 随本版交付；CI browser gate 修复亦在发布窗口中完成。
- **finalize authority precheck**：下载任何资产前比对 main / tag / source / draft-target 四元组，本版一次通过（见 §1）。

## 3. 部署与发布后验证（如实记录，含明确失败）

| 目标 | 结果 | 关键实测 |
|---|---|---|
| console 9VH92BJ | **DEPLOYED & VERIFIED** | 23:41:28–23:41:41Z 单次 swap（`swap242.log`）：备份 `.bak-2.0.41` 已建并校验旧 sha `a05c9e19…`；live `445c8bea…` / 9,005,056 B，`POSTHEALTH version=2.0.42`、`META42=True`、无 RESIDUAL；公网 `/installer` 返回 `SummriseSetup-2.0.42-canary.exe` / `b3f89023…` / 187,174,165 B |
| 设备 9VH92BJ | **2.0.42，sha 命中不重下 PASS** | current/previous = 2.0.42 / 2.0.41；受管 pack `b61a280fd7c690eb5d1d7f28bde3473ea1286c4657e96c5696aabafda94be665` / 224,965,632 B 与升级前逐字节一致，`PACKMISSING=0`，服务 RUNNING |
| 设备 84T3LIN | **2.0.42；pack-delivery-on-update = FAIL** | 有效版本转换 2.0.41 → 2.0.42 已 applied，但更新后 `browser\current\chrome-headless-shell.exe` 仍缺失；旧 pack 已按失败路径复制恢复。详见 §3.1 |
| 84T bridge / CPH4KB2 | 只读 PASS / 预期离线 | 7738 LISTEN pid 17436、nginx 5568/20848、反向 7736 ssh pid 17192、`GET / → 200`；CPH4KB2 约 20d 未连接，未连接/未升级 |

### 3.1 84T 的 pack-delivery-on-update 真机测试：**FAIL**

这是 2.0.41 遗留 UNVERIFIED 项的**有效、确定性重测**：时序正确——先把 pack 原子移走并确认
`browser_pack_missing=1`（23:27:31Z，`PRE_VERSION=2.0.41`，移动后仍在 2.0.41），再**单次** `sc.exe stop`
（约 23:31Z）；23:32:01Z 以旧 2.0.41 启动并触发 start check，23:32:20Z 写入
`update.applied from=2.0.41 to=2.0.42`。但 23:33:39Z 与 23:35:25Z 两次复核均见
`browser\current\chrome-headless-shell.exe` **MISSING**，`browser_pack_missing` 没有新增交付事件。
结论是明确的 **FAIL：版本变了、pack 没有被自动重装**；未回滚版本。按失败路径保留
`browser\.pack-pre-2.0.42` 作为证据并用复制恢复旧 pack（sha `b61a280f…` / 224,965,632 B、
`Google Chrome for Testing 158.0.8120.0`、`L1_OK=True`）。9VH 的 sha 命中/不重下是另一条路径的 PASS，
**不能替代**本项交付测试。

### 3.2 根因（只读诊断，代码以 tag `v2.0.41`/`v2.0.42` 为准）

交付只绑在**暂存阶段**：`updater.rs` 的 `Selection::Update` 分支才调用 `ensure_browser_pack`，
`Selection::UpToDate` 早退后不跑。23:09:18Z 的例行检查在 pack 仍在时命中 `Present`（不下载）；
23:27 移走 pack；23:32 的 swap 由 launcher 完成（`device/launch` 无 pack 交付逻辑），**swap 后没有任何组件重验
pack**。失败态 `BrowserPackState::Missing(reason)` 只写 `eprintln!` 到服务 stderr，不落持久事件，
因此设备日志/Events 中查不到交付失败行。二次原因：网络、磁盘权限与 LocalSystem 权限均非阻塞。
诊断保留的未证实项（无 stderr 落盘、暂存时刻精确返回值、23:32 当时 DNS/IPv6）未被写成结论。

### 3.3 发布后判据与 L1 偏差

发布后验证矩阵合计 **5 PASS / 0 FAIL / 1 UNVERIFIED**：指针、16 leaves + 全量 EXE SHA、
tag object/peel、console、CPH4KB2 离线 + bridge 只读均 PASS；`pack-delivery-on-update` 一项
**UNVERIFIED（未获通过判据）**，与 §3.1 的部署真机 FAIL 同时保留，均不写成 PASS。
**L1 偏差（诚实记录）**：本会话 MCP `browser.open` / `browser.eval` 工具名不可解析（`unknown tool`），
两机 L1 改用受管 exe 的真实 `--version` + `--headless --dump-dom` 回显（`L1_OK=True`，84T 恢复后回显
`browser-pack-2.0.42-84T-restored`）；不声称 MCP browser 工具通过。

## 4. 已知限制与回滚边界

- `SUMMRISE_OPS_STREAM` 默认 off：M0 T1–T6 / M1 T1–T2 只是在 tag 树内，未做运行时启用验证。
- pack 交付真机 FAIL：修复未进入 2.0.42；旧 pack 已恢复、证据保留，设备版本保持 forward-only。
- browse P1 仍按 `off → shadow → on` 分阶段 rollout；CPH4KB2 离线（约 20d）未触碰。
- 设备 forward-only（保留 `current`/`previous`）；console 保留 `.bak-2.0.41` 与旧 setup；公共指针仅经 finalize CAS，
  禁止手改产物/指针/锁；GitHub tag 与 release 不可撤回，后续 cycle 使用新 tag。
- 失败与恢复历史均保留：2.0.39 NO-GO、2.0.40 受管包人工恢复、2.0.41 finalize 恢复链、2.0.42 pack 交付 FAIL。

## 5. 发布后（未发布，面向 2.0.43）

以下均**晚于 v2.0.42 tag，未进入本版二进制**；列在此处仅为后续版本范围，不构成 2.0.42 已交付事实：

- **pack 交付 swap 后时序修复**：分支 `fix/update-pack-postswap`，提交 `3faab592` + 文档复核 `a5d07695`
  （未 push）。新增 `browser_pack.delivery` 持久事件、启动后无条件重验、CDN 同 scheme 跨主机重定向策略；
  TDD RED→GREEN、fmt/clippy 通过；下次真机版本转换须同时断言版本号、pack sha、交付事件三项。
- **M1-T4 frame publisher + hot-spin 修复**：分支 `feat/m1-t4-frame-publisher`，提交 `f103ea0e` +
  `d177c664`（未 push）。设备 `GET /ops/frames` WS 与 console relay 上游接通；评审 `review-m1-t4-fix.md`
  为 APPROVE，hot-spin 由双侧 park（20 ms 有界轮询 + `mpsc(16)` 背压）消除；真机 fps/首帧仍未测量。
- **xterm v5 `setOption` 真 bug 修复**：step27 诊断定位 `panel-terminal.js` 在 xterm 5.x 上调用已移除的
  `term.setOption("theme", …)`，scheme 切换时抛 `TypeError`；改为 `term.options.theme = …`，
  commit `9b2027f3` 已 push 到 main（`fix(web): re-theme the panel terminal through xterm 5 options`）。
  该 bug 在 2.0.41 / 2.0.42 中均存在，修复面向 2.0.43；未放宽任何 classifier / 断言。
- **panel Overview / IA 清理**：控制台面板 Overview 与 IA 的后续清理（视觉复核 1280/390 截图、
  panel-IA 设计证据）仍在推进，未纳入本 tag。

## 6. 证据索引（均在 `.superpowers/sdd/round36-release/`）

`release-2.0.42-tag-installer-draft.md` · `release-2.0.42-finalize.md` · `ledger-2.0.42-release.md` ·
`finalize-config-2.0.42.json`(+`.sha256`) · `hold-smoke-2.0.42.*` · `execute-draft-2.0.42.log` ·
`execute-finalize-2.0.42.log` · `evidence-2.0.42/release-final-327o30x7/` · `public-verify-2.0.42.json` ·
`draft-2.0.42-*`(16 资产 + issue.json) · `tag-2.0.42-{create-push,verify}.log` ·
`installer-2.0.42.{run,jobs,steps,draft}.json` + `installer-2.0.42.job.log` ·
`deploy-2.0.42-executed.md` · `diagnose-pack-delivery-failure.md` · `update-pack-post-swap-fix.md` ·
`m1-t4-frame-publisher.md` · `review-m1-t4-fix.md` · `fix-ci-step27-flake-round3.md`。
