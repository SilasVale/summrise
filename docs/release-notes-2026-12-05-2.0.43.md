# 2.0.43 发布说明（2026-12-05 草稿快照）— **已发布：canary / pre-release**

> **状态：已发布（canary / pre-release，channel `canary`，public pointer `2.0.43` sha256 `654e3548…`）。** 发布记录见 [RELEASE.md](RELEASE.md) 的「Release 2.0.43 (2026-12-05) — PUBLISHED (canary / pre-release)」，已发布的双语说明见 [2.0.43 canary 发布说明](release-notes-2026-12-05-2.0.43-canary.md)。本文件是发布前的草稿快照，正文保留写作时原文：「截至本稿写作，没有 tag / CI 绿 / finalize / 指针推进」描述的是写作当时的状态，不是当前状态。最终发布门与红线见 `E/release-2.0.43-plan.md`（`E/` = `.superpowers/sdd/round36-release/`，本地证据，不在仓库中）；前序已发布版见 [2.0.42 发布记录](release-notes-2026-12-05-2.0.42.md)；总索引见 [RELEASE.md](RELEASE.md)。

本稿盘点 2.0.42（`be3b2697`）之后的内容。每一项「on main」均先用本地 git 对象、再用匿名 GitHub API 核实后才写入（§1）。写作时公开 `origin/main` = **`d82620c56008685b73284d7202e7cd20bfa8bb39`**（API `commits/main` 回读，2026-12-05；本地 `refs/heads/main` `936e9d01` 不是权威口径）。**如实提示：2.0.42 的受管 pack 交付在真机版本转换中 FAILED，2.0.43 未经第 3 节三断言不得宣布 good。**

## 1. 提交核验方法与逐条结论（先验证，后落笔）

方法（原始响应见 `.superpowers/sdd/round36-release/release-2043-verify/`）：

- 本地：`git cat-file -t <sha>` 确认对象为 commit；`git merge-base --is-ancestor <sha> origin/main` 返回 0 才是 main 祖先。
- 匿名 API（无需 token，带 token 反而 401）：`GET /repos/SilasVale/summrise/commits/main` 取 tip；`GET /repos/SilasVale/summrise/compare/<40位sha>...main`，`status=ahead` 且 `behind_by=0`（或 tip 自身 `identical`）才记为 **on main**；**404 = 远端无此提交**（只存在于本地 loose object）。`/commits/<短sha>` 会返回 422，故一律用全 SHA / compare。
- 复核等价补丁：`git show --format= --no-color <sha> | sha256sum` 逐字节比对。

| 提交 | 主题 | 核验结论 |
|---|---|---|
| `4453e837` | feat(panel): restore the overview landing and remove duplicate navigation | **on main**（compare ahead_by=1） |
| `d82620c5` | test(panel): migrate rendered expectations to the single Overview IA | **on main**（= 公开 main tip，identical） |
| `e987ffc4` | fix(console): unify terminology and empty-state copy | **on main**（ahead_by=3） |
| `3ca89c42` | test(console): accept the wrapping device strip and the new overview copy | **on main**（ahead_by=2） |
| `7e502be2` | refactor(console): one source for fleet facts and actions | **NOT on main**（API 404；本地 loose object）→ pending |
| `469dbc0e` | perf(console): reserve the dashboard space and stop the scroll layout thrash | **NOT on main**（API 404）→ **pending merge** |
| `9b2027f3` | fix(web): re-theme the panel terminal through xterm 5 options | **on main**（ahead_by=7） |
| `7ed90814` | fix(update): verify the pack after the version swap | **on main**（ahead_by=12） |
| `c9eb9979` | docs(update): precise delivery guarantees and verification assertions | **on main**（ahead_by=11） |
| `f26744c7` | test(device): assert the pack delivery invariants | **NOT on main**（API 404）→ pending |
| `4b23f455` | feat(ops): publish device frames through the console relay | **on main**（ahead_by=10） |
| `d177c664` | fix(ops): await frame notifications instead of spinning | 分支形态 **NOT on remote**（API 404）；**同补丁已作为 `5b5f2ef7` on main**（ahead_by=9），两者 `git show` 补丁 sha256 均为 `bbc319b5…30f6f2` |
| `a14777ab` | chore(js): delete unreferenced sources | **on main**（ahead_by=6） |
| `835e62ea` | chore(device): delete unreferenced frame helpers and unused deps | **NOT on main**（API 404）→ pending |
| `53b8bd56` | fix(landing): keep the nav apart at mid widths and make fingerprints idempotent | **NOT on main**（API 404）；站点部署另见 §4 |
| `aa6fa13f` | docs: align the first-run path and pack notes with 2.0.42 | **NOT on main**（API 404）→ pending |
| `15bee770` | docs: add the product UX quality bar | **on main**（ahead_by=4） |

## 2. 已在公开 main 的内容（按功能归纳）

- **panel IA 合并**：`4453e837` + `d82620c5` 均 on main。单一导航、Overview 四统计块、版本单源、死按钮移除、768 rail、触控、Activity preset、xterm 延迟加载等清理随这两条提交进入 main；`d82620c5` 把 rendered 期望迁到单一 Overview IA。本版**未**对这些内容做新的真机 UX 验收。
- **console 文案**：`e987ffc4`（统一术语与空状态文案）on main；`3ca89c42` 是对应 gate 更新（接受换行 device strip 与新 Overview 文案），on main。**不改变交付判据**。
- **xterm v5 真 bug 修复**：`9b2027f3` on main（`fix(web): re-theme the panel terminal through xterm 5 options`）。xterm 5.x 已移除 `setOption("theme", …)`，scheme 切换时抛 `TypeError`；改为 `term.options.theme = …`。**该 bug 在 2.0.41 / 2.0.42 中均存在**，修复面向 2.0.43；未放宽任何 classifier / 断言。
- **pack post-swap 修复的代码与文档**：`7ed90814`（swap 后无条件重验 pack）+ `c9eb9979`（交付保证与断言文档）on main。含 `browser_pack.delivery` 持久事件与 CDN 同 scheme 跨主机重定向策略。**代码在 main 只证明已写，不证明真机交付成功**（§3）。
- **M1-T4 帧发布器**：`4b23f455`（设备帧经 console relay 发布）on main；hot-spin 修复的分支形态 `d177c664` 不在远端，但其**逐字节等价补丁**已作为 `5b5f2ef7` on main（20 ms 有界轮询 + `mpsc(16)` 背压）。真机 fps / 首帧仍未测量；`SUMMRISE_OPS_STREAM` 默认 off。
- **JS 死代码删除**：`a14777ab` on main，只删零引用源码，不影响 pack 路径。
- **UX 质量文档**：`15bee770` on main，新增 `docs/ux-quality-bar.md`；这是文档，不是 gate 运行结果。

## 3. 2.0.42 的硬失败与 2.0.43 验收红线（**不得省略**）

**2.0.42 自己的受管 pack 交付在真机版本转换中 FAILED。** 84T3LIN 先把 `browser\current` 原子移走并确认 `browser_pack_missing`，执行一次 `sc.exe stop SummriseLaunch` 后版本确实 2.0.41 → 2.0.42 applied，但 `browser\current\chrome-headless-shell.exe` **没有自动重装**；旧 pack 按失败路径从 `.pack-pre-2.0.42` 复制恢复（sha `b61a280f…be665` / 224,965,632 B，版本/L1 通过），版本未回滚。发布后矩阵为 5 PASS / 0 FAIL / 1 UNVERIFIED，该项未获通过判据。证据：`deploy-2.0.42-executed.md:4,18-30`、`diagnose-pack-delivery-failure.md:74-83`、[2.0.42 发布记录 §3](release-notes-2026-12-05-2.0.42.md)。

因此 **2.0.43 在下列三断言全部通过前不得宣布 good / 不得 declare success**；版本 applied、console 与 bridge PASS 都不能替代（计划 §0 / §3.5）：

1. **(i) 版本号**：84T 的 `current.txt` = 2.0.43、`previous.txt` = 2.0.42、`state.json` 的 `install.version` = 2.0.43、`service.startedAt` 为本轮新启动时刻、`service.state` = running。
2. **(ii) pack exe**：`browser\current\chrome-headless-shell.exe` 存在，Length = **224,965,632**，sha256 = **`b61a280fd7c690eb5d1d7f28bde3473ea1286c4657e96c5696aabafda94be665`**。
3. **(iii) 持久交付事件**：`events.jsonl` 中存在 `version=="2.0.43"` 的 `browser_pack.delivery` 行，且 `ts_ms >= startedAt_ms`、`outcome ∈ {"present","installed"}`、`exe_sha256` 等于上述值、`reason_kind=="none"`，该 version 在该次启动之后**没有** `missing` 行。事件为 detached spawn，最多滞后 10 min；**等待不等于 PASS，等不到即 FAIL**。

## 4. 未进入公开 main 的 pending 项（不计入已交付事实）

- **console 结构 / 性能**：`7e502be2`（单一 fleet facts 来源、单一 ⋯ 菜单）与 `469dbc0e`（预留仪表盘空间、消除 scroll layout thrash）**均为 API 404 / pending merge**，其内容文件（如 `fleetFacts.ts`）不在公开 main 树上。证据 `uxperf/perf-fix/{before2,after2}-console.log` 记录同一 fixture 下 **CLS phone 0.1716 → 0.0304**、**LT 1x 348 ms → 70 ms**、trace layouts>50ms 由 1–3 降到 0–2；这些数字来自 `console-structure-followup` 工作树的本地构建测量，**不是 2.0.43 已发布或已实测的线上结果**，不得写成 shipped。
- **pack 测试断言**：`f26744c7`（assert the pack delivery invariants）API 404，pending；三断言的权威口径仍是计划 §3.5 与 `c9eb9979`，不是这条测试提交。
- **Rust 零引用删除**：`835e62ea`（删未引用 frame helpers / 依赖）API 404，pending；不并入本版事实。
- **landing 刷新**：`53b8bd56` API 404，commit **不在 main**；但站点层面已有部署回读证据：`post-deploy-http.verify.json`（2026-12-05T06:04:37Z）live index sha256 = 本地构建 `dd095ef6…075c`，`site.0cac9e4dbd.css` / `site.c05990a2de.js` 等指纹 200、无 5xx。注意 `all_curl_ok=false`（两个资产 curl transport timeout），故只写「站点已部署且主要回读一致」，不写「全部请求干净通过」，也不写「commit 已在 main」。
- **docs 一致性**：`aa6fa13f`（first-run 路径与 pack 文档对齐 2.0.42）API 404，pending。
- **gate 硬化（layout / perf / a11y）**：`scripts/layout-gate.mjs`、`scripts/device-ui-a11y*.mjs`、`device/console/web/scripts/a11y-audit.mjs` 已在 main 树，但本轮针对 UX 审计发现项的硬化改动**未逐条核到公开 main 的新提交**，一律按 pending 处理；证据 `ux-responsive-matrix.md`、`ux-perf-budget.md`、`ux-interaction-a11y.md` 记录的是审计/测量，不是已通过的 gate 运行。

## 5. 发布门与回滚边界（本版均未执行）

2.0.43 仍须按计划 §2 逐门执行：最新 main attempt-1 CI 绿（5/5 jobs、a11y 25/25，同 SHA 复跑不算）→ 冻结 → annotated tag `v2.0.43` → installer authority tuple 恒等 → 单一 16-asset draft → finalize HOLD / 单次 draft / 单次 finalize（四 SHA precheck fail-closed）→ §4 发布后矩阵。设备 forward-only、`sc.exe stop` 只允许一次、永不 `sc start`、指针仅经 finalize CAS、tag/release 不可撤回。本稿不产生任何 tag、指针、资产或部署动作。

## 6. 证据索引

验证记录：`.superpowers/sdd/round36-release/release-notes-2.0.43-draft.md`（写作与逐条核验）· `release-2043-verify/{main-tip.json,main-commits-p1.json,compare/*.json}`。
内容/判据：`release-2.0.43-plan.md`（§0 红线、§3.5 三断言、§4 后验矩阵）· `deploy-2.0.42-executed.md` · `diagnose-pack-delivery-failure.md` · `update-pack-post-swap-fix.md` · `review-m1-t4-fix.md` · `ux-copy-audit.md` · `ux-perf-budget.md` · `ux-interaction-a11y.md` · `ux-responsive-matrix.md` · `uxperf/perf-fix/{before2,after2}-console.log` · `post-deploy-http.verify.json` · `post-deploy-browser.verify.json`。
tracked 相邻文档：`release-notes-2026-12-05-2.0.42.md` · `docs/ux-quality-bar.md`。
