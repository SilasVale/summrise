# 2.0.43 canary 发布记录（2026-12-05，已发布 / pre-release）

> 本文件记录 v2.0.43 的发布事实。发布时刻 **2026-12-05T15:35:06Z**，GitHub release `470354487`，tag `v2.0.43` → commit `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed`，**16 assets**；渠道为 `canary` / **pre-release**，**console 与两台在线设备已升级到 2.0.43（`DESKTOP-CPH4KB2` 离线未升级）**。发布事实取自 `.superpowers/sdd/round36-release/release-body-2.0.43-final.md`（已发布 release body）与 `release-2.0.43-tag-pushed.md`。发布前的核验草稿保留在 [2.0.43 草稿](release-notes-2026-12-05-2.0.43.md)；前序版见 [2.0.42 发布记录](release-notes-2026-12-05-2.0.42.md)；总索引见 [RELEASE.md](RELEASE.md)。

## 1. 双语摘要（逐字取自已发布 release body）

Summrise 2.0.43 is a canary release built from frozen main at source commit `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed`, the console contrast gate fix; CI run `47523668166` was green on that exact commit. It carries the four fixes queued after 2.0.42: the post-swap fix for managed browser-pack delivery on version updates, the M1-T4 frame publisher with its hot-spin fix, the xterm v5 `setOption` re-theme fix, and the panel Overview/IA cleanup.

Summrise 2.0.43 是一条 canary（金丝雀）版本，构建自冻结的 main，源码提交为 `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed`（控制台对比度门禁修复），CI 运行 `47523668166` 在该提交上首轮通过。它带上了 2.0.42 之后排队的四项修复：版本更新时托管浏览器包交付的交换后修复、M1-T4 帧发布器及其热自旋修复、xterm v5 `setOption` 主题重设修复，以及面板 Overview/IA 清理。

## 2. 发布事实

| 项目 | 最终值 |
|---|---|
| published | **2026-12-05T15:35:06Z**；pre-release / canary；release id **`470354487`**；tag `v2.0.43` → commit `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed`；16 assets |
| source / tag | 冻结 main `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed`（控制台对比度门禁修复）；annotated（`git tag -a`，**未签名**）`v2.0.43`，tagger SilasVale `1796477067 +0000`，message `Summrise 2.0.43`；经 relay push `* [new tag] v2.0.43 -> v2.0.43`；commit `verification.verified=false` |
| CI / installer | ci run `47523668166` attempt **1** `completed/success`，head `0a91d5ef…`，5/5 jobs 绿（device、Windows lifecycle、landing、console web、macOS smoke provisional）；installer run `47524862060` success |
| assets | **16/16**；setup `SummriseSetup-2.0.43-canary.exe` **187,309,911 B**，sha256 **`41c367ec86fc159ba5fbefd0e1b33540e930f1237ee59e17d35281f4a3b07762`**；device exe `6e097a8f3aa6a2229b0cd5c39b9b0ca6d3eeadc327da746b21292bc57c536535` / 25,956,864 B；console exe `27c67e4eafa245ccf0054afaab39985250b17a64a01992c4bb40bb9bc89c2185` / 9,200,640 B |
| 公共指针 | `https://console.saisi.online/installers/release-canary.json` → **200 / 605 B**；version `2.0.43`、channel `canary`、`min_version 0.1.0`；raw sha256 **`654e35483b344e1ef7c3340ce13095548d68215648ddc9968a1ee708c95ff32d`**；上一版 2.0.42 指针 `4b25fdc609e527226f3641b4947f4edd504172b3a064ae5bab4e40f933c6660a` / 605 B |
| integrity | 资产 Ed25519 签名（每个文件资产带 `.sidecar.json`）；release API 的 16 个 digest 与 release body 表逐项一致；`SHA256SUMS` 1,405 B / sha `a5e9388fdff6c54793a9883d2cb9a85ab82fc3a0e428797efc411a9120556ba6`，`READY` 65 B / sha `88b4f9cfdde34ba886039f8be0947257d53c33ea9d4eb3c8f4ea1af36f4de388`；无重发布，draft `470354487` 的字节即发布字节 |

## 3. 本 canary 携带的内容（逐条取自 release body，不新增功能）

- Managed browser-pack post-swap delivery fix — queued after the 2.0.42 update test, for 2.0.43 (`docs/RELEASE.md`, post-tag backlog).
- M1-T4 frame publisher + hot-spin fix — queued for 2.0.43 (`docs/RELEASE.md`, post-tag backlog).
- xterm v5 `setOption` re-theme fix — queued for 2.0.43 (`docs/RELEASE.md`, post-tag backlog).
- Panel Overview/IA cleanup — queued for 2.0.43 (`docs/RELEASE.md`, post-tag backlog).
- Source: frozen main `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed`; CI `47523668166`, attempt 1 green (`release-2.0.43-tag-pushed.md`).

## 4. 渠道、rollout 与已知限制

- 渠道为 `canary` / **pre-release**，不是稳定通道。部署结果：console 在 `DESKTOP-9VH92BJ` 升到 `2.0.43`（`/health` 与页面 meta 均为 `2.0.43`，回滚副本 `.bak-2.0.42` 保留）；`DESKTOP-9VH92BJ` 与 `DESKTOP-84T3LIN` 两台设备升到 `2.0.43`（current/previous `2.0.43`/`2.0.42`、service running、设备 exe sha256 `6e097a8f…`、无新 `browser_pack_missing`）；`DESKTOP-CPH4KB2` 离线，未升级。发布后 `verify-release --version 2.0.43` 为 **41 PASS / 0 FAIL**。
- known limits（逐条取自 release body）：Windows 交叉目标编译在本 Linux host 无法完成（`lib.exe` 缺失），未新增 Windows 专用 API；三个 `panel_browser_api::*` 失败为本地环境问题、在 Playwright Chromium 下通过，不是 released-tree 声明；M1 frame-channel 实测证据与 `release-2.0.43-integration.md` 不在 v13.2 pack 中；`console-postmerge-verify-v2.md:39` 未重跑 `npm test` / `typecheck` / `gate:browser`，相关说法来自更早的树。
- finalize 记录：一次 draft 之后一次 finalize，终态 `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`、`pointer_last:true`（证据 `evidence-2.0.43/release-final-4_c3kjma/result.json`）；冻结的 finalizer 未修改（sha256 `f60e3d2e…`，config `7ab14a97…`），通过传输注入 wrapper 读取一次性 prefetch 缓存，16 个资产（225,391,419 B）逐一与 draft 的 GitHub digest 比对通过；缓存代答这一事实在 round-12 ledger 中披露，发布字节另由 Windows 设备以公网 HTTPS 独立复核。

## 5. 证据索引

`.superpowers/sdd/round36-release/release-body-2.0.43-final.md`（已发布 release body，双语摘要与 16 资产表来源）· `.superpowers/sdd/round36-release/release-2.0.43-tag-pushed.md`（冻结 main、CI 5/5、tag 形态与 push）· tracked：[docs/RELEASE.md](RELEASE.md) · [2.0.42 发布记录](release-notes-2026-12-05-2.0.42.md) · [2.0.43 发布前草稿](release-notes-2026-12-05-2.0.43.md)。
