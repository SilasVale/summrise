# 2.0.40 发布记录（2026-12-04，最终事实）

> **后续（2026-12-04）：[2.0.41 已真实发布](release-notes-2026-12-04-2.0.41.md)**，其中 update
> 本身交付受管 pack 的方案已合入 tag 树；真机交付验证仍 deferred to 2.0.42。本文件继续记录
> 2.0.40 的发布与人工恢复事实。

本文件记录 2.0.40 的最终发布事实：每项均为 API/本地实测或证据确认。发布源是
`origin/main` = **`3e126e389096da182228b6687ef72cf06af5b3b2`**（annotated `v2.0.40` tag object
`8bae35c0d09d1ed3024d061cfae5e0a8e61228fb` → `3e126e38`）。失败的 `v2.0.38` 与 `v2.0.39`
tag 均保留、未重写；本版是冻结绿 main 上的新 cycle，不是对失败 tag 的改写。
**未随本版发布的在途工作单独标为「tag 之后合入」，不混写成 2.0.40 已交付。**

## 1. 发布事实（实测）

| 项目 | 最终值 |
|---|---|
| source / tag | `main` `3e126e389096da182228b6687ef72cf06af5b3b2`；annotated `v2.0.40` tag object `8bae35c0d09d1ed3024d061cfae5e0a8e61228fb`，peeled `3e126e38` |
| CI | ci.yml run `47299621966` attempt 1 `completed/success`，head_sha `3e126e38`，5/5 jobs；扩展 a11y unit 门禁（25/25）在该 SHA 通过 |
| installer | installer.yml run `47302032380` attempt 1 success（ref `v2.0.40`，head_sha `3e126e38`）；step 13 `prepare browser pack` success，step 20 接受 `actual setup bytes: 186863273`，step 21 authority gate success |
| draft / 发布 | GitHub release `468925293`，**16 assets / 16 leaves**；finalize 后 `publish.json` `draft=false` |
| finalize | `release-2.0.40-finalize.md` 的显式 `state: PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`，`pointer_last=true`；证据目录 `evidence-2.0.40/release-final-usep_gmv/`；仅一次 `--phase draft`（`DRAFT_VERIFIED`）与一次 `--phase finalize`，无 Refusal、无重试 |
| finalize config | `finalize-config-2.0.40.json` 5,925 B，sha256 `9089ecb5a00a99cb91fd15c158ef535729e6857c6dcb56f74bb6e17d99ac35d4`（`--check-mapping` 四检通过） |
| 公共指针 | `https://console.saisi.online/installers/release-canary.json` → HTTP 200、**605 B**，version `2.0.40`，doc sha256 `5e09d2a07a69ca6af4d6d797b75219c4a291a97f0556e971d47fd80aac912951`，raw bytes sha256 同值，issuedAtMs `1796375893791`；上版 `bf37d515…6533`（2.0.37）经 finalize CAS 推进，未手改；两次 GET 字节一致 |
| 16 leaves | `https://console.saisi.online/installers/releases/v2.0.40/canary/` 16/16 HEAD/GET 200，尺寸与 sha256 全匹配（含 `SHA256SUMS` 1,405 B / `624cca9a…` 与 `READY` 65 B / `1ee6461b…`，`READY` body = `sha256(SHA256SUMS)`） |
| 关键资产 | setup `92abbcd92477dedc5aada5accb42315c61dfd863af5a9c1a8e9c2dd7573001b4` / **186,863,273 B（≈186.9 MB）**；device exe `53d355a5d3aaeadcabfbc378a797faec1295229c261d64b6b9eb1315aaf4e7ec` / 24,777,728 B；console exe `170a60f95db876ec783cf712a2004b8d727f5389067e79667bc534f36997538a` / 8,624,128 B；inventory sha `fbea01848bc59305ce820eee357c99997843c74fb12678576f03cf59492b93a5` |
| 设备 / console | console 9VH92BJ 部署并核验 2.0.40；两机自动升级 2.0.40（pid 56124/19964），受管 pack 经人工操作恢复后验证通过；发布后 6/6 PASS（首轮 STOP/FAIL 作历史保留）。详见 §6 |

## 2. 从 128 MiB 阻塞到受信签名器升级（authorized revision bump）

- **根因链**：2.0.38 installer run `47270893396` 的 setup 为 186,867,464 B，超过 `summrise-release verify-artifact` 的 134,217,728 B（128 MiB）上限，step 20 失败、无 draft。2.0.39 代码侧已把 artifact 与 console installer 上限提到 **512 MiB**（`device/release/src/verify.rs:22`、`device/console/src/http.rs:80`，v2.0.40 tag 树已核实），但冻结的受信签名器 `trusted-cli-copy-1/summrise-release`（`c9d5a844…`，3,019,024 B）仍强制旧上限，HOLD smoke 因此 REFUSED。
- **授权升级**：从 v2.0.40 的源树/released tag 以记录的 toolchain（rustc/cargo 1.98.1）重建 `summrise-release`，产出 `5188ef9832a28474e181962c235d6ffb6e493edf31f63eeed39af5b37c6117f3` / 1,229,752 B，以 mode `0555` 冻结为 `trusted-cli-copy-2/summrise-release`；`copy-1` 原样保留为历史证据。`finalize-release.py` 的 `TRUSTED_CLI/_SHA/_BYTES` 同步更新并保留旧 pin 与升级理由，7/7 finalizer 测试通过。
- **独立复审**：`review-trusted-signer-bump.md` 判定 **APPROVE**——独立重建得到逐字节相同的 sha/尺寸；真实 186,837,260 B bundle 的 `verify-artifact`/`verify-document`/helper 全链 rc=0；负对照 copy-1 仍以 `expected 1..=134217728` 失败；未放宽任何 key/pin/执行路径。残余风险：本机重建的 verifier 与 CI 构建的 CLI（`e9a407bf…`）不同，跨主机/工具链逐字节可复现未被证明。
- **finalize authority precheck**：2.0.39 第二次尝试在下载 16 资产约 40 分钟后被 `main/tag/source SHA differs` Refused（main 在 tag 后前进）。随后新增 fail-closed 预检（commit `63f1101f`，18/18 测试），在任何资产下载之前比对 main tip、peeled tag、`source_sha`、draft `target_commitish`。**该 precheck 不在本版 tag 树内**，故本次在下载前手工完成同样的四元组核对：`GET /commits/main` = tag peel = `GET /commits/v2.0.40` = `GET /releases/468925293.target_commitish` = `3e126e38…`，draft=true、16/16 uploaded；预检后才开始 HOLD smoke。

## 3. 本版实际交付（v2.0.40 tag 树内核实）

- **512 MiB 上限修复**：artifact verifier、finalize `MAX_BYTES`、`scripts/verify-release.sh` 两处 fetch cap 与 console installer broker 一致提到 536,870,912 B；边界测试含 512 MiB 与 186,867,464 B 稀疏文件用例。这是首次让 pack-carrying setup 完整走通 installer 的版本。
- **首次自带 headless-shell pack 的安装包**：installer `prepare browser pack` 以固定版本 **158.0.8120.0**、zip sha256 `1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736`（129,166,143 B）下载并 fail-closed 校验，`-DBROWSER_SOURCE` 传入 makensis；安装到 `<install>\browser\current\chrome-headless-shell.exe`（224,965,632 B）。setup 从 packless 的 93,484,808 B 增至 186,863,273 B。发布前有本地预演脚本 `scripts/rehearse-browser-pack.sh`（版本/pin 每次比对，错误 zip 与 pin drift 均 fail-closed）。
- **panel P2 follow-ups**：事件表 `<th scope="col">`、禁用控件 `aria-describedby` 原因提示、token 字面量改 CSS 变量、可见文案去开发者化（原始 pid/键仍留在 Copy diagnostics）；panel Rust 150/0、semantic 36/36、layout gate 390/1280 0 failure。
- **a11y CI gate**：`the extended device UI a11y gate (real Chrome)` 已在 tag 树 CI 中，fail-closed、无 `continue-on-error`，unit 25/25。
- **Forward B1**：设备侧 forward 契约、事件闭集、allowlist；console 页面按该 wire 变化重建（`build-web.sh --check` 通过）。
- **memory guard**：`scripts/gate-resource-guard.sh` / `kill-orphan-browsers.sh` 的 orphan sweep 收紧、allowlist dry-run、`--force` 边界与运行手册。
- **pack rehearsal**：本地预演脚本随版落地（不接入 CI）。

## 4. tag 之后合入、未随 2.0.40 发布的工作（避免误记）

以下改动已在发布冻结解除后由 integrator cherry-pick 到新的 main（10:20Z 起 remote main =
`aa8f3bd9c25f72e78afa3254b256584a4a0e7f80`，`integrate-2.0.39-held-work.push.log` / API 复核），
**不在 v2.0.40 tag 树/publish 二进制内**，不应记为 2.0.40 已交付；它们属于后续版本：

- **panel 390 修复链**：标签精简 `9a6ac2a0`、CTA 底部遮挡 `2e16f18e`、关闭态菜单幽灵命中盒 `fef4ba01`、a11y 基线去 pin/更新 `4f29c4ba`→`4fdd5e7f`，以及 layout gate 的 DevTools 等待诊断重试 `80c1086e`。tag 树中相关 CSS 规则计数为 0；实测修复后 a11y rendered 25/25、390/1280 layout 0 failure。
- **a11y rendered CI gate**（lane B `1bf834b7`）：tag 树中不存在 `device-ui-a11y-rendered` CI 步骤；它随上述 held work 合入。
- **Forward B2**：lane C 的 `health/restarts/last_probe_ms/blocked_reason` 字段（`15e6dfb0`）与 lane B console 可见性 + dist（`d5836939`）均不在 tag 树；tag 的 `forward.rs` 无这些字段。
- **finalize authority precheck**（`63f1101f`）：如上，2.0.40 finalize 用手工四元组核对代替。
- **browse P1**（Rust broker/adapter 安全修复）仍在评审/准备，未随本版发布。

## 5. 失败历史（tag 保留，不重写）

| 版本 | 结果 | 关键事实 |
|---|---|---|
| 2.0.38 | 发布前放弃 | installer `47270893396` step 20 失败：setup 186,867,464 B > 128 MiB；无 draft、无 finalize、指针未动；tag object `2bb8163a…`→`ad94e78b` 保留；canonical `release-2.0.38-finalize.md` 不存在 |
| 2.0.39 | 两次 NO-GO | tag object `33408c6e…`→`27cb4839` 保留；installer `47284335581`、draft `468805648` 16/16；attempt 1 HOLD 被旧 signer 的 128 MiB cap REFUSED；attempt 2 被 `main/tag/source SHA differs` 拒绝（均未进入 execute 阶段）；旧 draft 经 `DELETE` HTTP 204 清理；canonical `release-2.0.39-finalize.md` 保持不存在 |
| 2.0.40 | 成功 | 新 tag `8bae35c0…`→`3e126e38`，fresh draft `468925293`，一次 draft + 一次 finalize 成功，指针 2.0.37→2.0.40 |

## 6. 升级、部署与 managed-pack 验证

以 `deploy-2.0.40-executed.md`（含 §7–§11 恢复 addendum，task-516）与 `post-release-2.0.40-executed.md` 为准：**最终判据 6/6 PASS（恢复后）**；首轮 10:03–10:31Z 的 STOP（managed pack 缺失）作为历史保留如下，未被抹去。

| 目标 | 结果 | 关键实测 |
|---|---|---|
| console 9VH92BJ | **DEPLOYED & VERIFIED** | 10:26:27–10:26:39Z 单次成功 swap（后台 `swap240b.log`）：live sha `170a60f9…` / 8,624,128 B，`POSTHEALTH version=2.0.40`，页面 meta 2.0.40、旧版本残留全 False；备份 `.bak-2.0.37` sha `1d63046c…` / 8,620,032 B（此前不存在，未覆盖）；staged `SummriseSetup-2.0.40-canary.exe` sha `92abbcd9…` / 186,863,273 B；公网 `/installer` 返回 `filename=SummriseSetup-2.0.40-canary.exe`、`version=2.0.40`、`available=true` |
| 设备 9VH92BJ | 自动升级到 2.0.40 → **首轮 STOP → 操作恢复后 PASS** | pid `56124`（restart 10:10:43Z），health ok/2.0.40/canary，`current.txt=2.0.40`、`previous.txt=2.0.37`；首轮 `<install>\browser\current\chrome-headless-shell.exe` = False（STOP 历史）；恢复后该文件 224,965,632 B / sha `b61a280fd7c690eb5d1d7f28bde3473ea1286c4657e96c5696aabafda94be665` / `--version` 158.0.8120.0，`browser_pack_missing` 0 命中，L1 `browser.open`/`browser.eval` 首次成功 |
| 设备 84T3LIN | 自动升级到 2.0.40 → **首轮 STOP → 操作恢复后 PASS** | pid `19964`（restart 10:10:52Z），health ok/2.0.40/canary；首轮 pack = False（STOP 历史）；恢复后同 sha `b61a280f…` / 224,965,632 B / 158.0.8120.0，`browser_pack_missing` 0，L1 冒烟首次成功；84T bridge 只读复核 PASS |

**首轮 FAIL 历史**：setup 确实携带 pinned headless-shell pack（CI step 13 与 installer 资产可证），但两机的 launcher 自主更新只替换了 device exe/json（`versions\2.0.40` 仅两个文件），**pack 未随更新落地**（`browser_pack_missing`），命中 STOP 条件；首轮 L1 冒烟、managed exe 的 size/sha/版本读取、84T bridge 复核、CPH4KB2 连接均未执行，也未执行 `sc.exe stop/start`、未回滚。

**操作恢复（10:38–10:48Z，非产品修复）**：按 installer 布局从 pinned URL 下载 CfT `158.0.8120.0` zip（129,166,143 B，fail-closed sha `1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736`），解压得到 `chrome-headless-shell.exe`（224,965,632 B / sha `b61a280f…`），以同卷原子 rename 落到两台设备的 `<install>\browser\current\`（9VH `run-1796380714928-24`；84T 在 IPv4 修复后 `run-1796381225412-35`）。恢复后两机 `events.jsonl` 的 `browser_pack_missing` 为 **0**，真实 `browser.open` + `browser.eval` L1 冒烟两机首次成功（无 `ChromeNotFound`）；84T bridge 只读复核 PASS（7738/nginx/task 0/reverse 7736，`run-1796381155950-32`）；CPH4KB2 仍预期离线。**这是人工操作恢复，不是 auto-update 已修复**：in-place update 仍不交付 pack，产品缺陷修复另行跟踪（见 §7）。

**发布后验证最终 6/6 PASS**（`post-release-2.0.40-executed.md` addendum，10:49–10:51Z）：item 1 指针两次 GET 一致/605 B/2.0.40/sha；item 2 16/16 leaves 匹配 SHA256SUMS 且 `READY=sha256(SHA256SUMS)`；item 3 tag object `8bae35c0…`→`3e126e38`；item 4 两机 2.0.40 + 受管 pack + L1 冒烟（恢复后）；item 5 console 2.0.40 / page meta / `/installer`；item 6 CPH4KB2 预期离线 + 84T bridge 只读。首轮 item 4 FAIL / item 6 PARTIAL 保留为历史。

## 7. 已知限制

- **CPH4KB2 离线**：2.0.0，约 19 天未连接，MCP `device not connected`；本轮未连接、未升级，不记为已验证。
- **browse P1 未入 2.0.40**：Rust broker/adapter 的安全 P1（脱敏、session 归属、下载/剪贴板拒绝、URL/重定向复核、7 MiB 截图上限、Unix cgroup fail-closed）不在 tag 树；`SUMMRISE_BROWSE_BROKER` 默认 `off`，legacy 路径不变。
- **§4 所列的在途工作不在本版二进制内**：panel 390、a11y rendered gate、Forward B2、authority precheck 均已在发布后合入新 main（10:20Z 起 main tip `aa8f3bd9…`），但晚于 v2.0.40 tag。
- **in-place auto-update 不交付受管 pack（产品缺陷；设备侧已由人工操作恢复）**：首轮两机自动升级到 2.0.40 后 `browser\current\chrome-headless-shell.exe` 均缺失（递归搜索 0 命中），发布后验证 item 4 FAIL / 整体 STOP；随后按 pinned CfT zip 手工恢复并复验通过（6/6 PASS），详见 §6。根因与处置：first setup installs the managed pack; in-place auto-update 2.0.37→2.0.40 does not carry it — operational recovery in progress (pinned CfT 158.0.8120.0, sha 1bdd1b02…), product fix tracked (update must deliver/install the pack), target 2.0.41（task-555）。**这是人工操作恢复，不是 auto-update 修复**；后续版本必须让 update 本身交付/安装 pack。
- **恢复前后差异须区分**：恢复前 item 4 FAIL、item 6 PARTIAL 是历史事实；恢复后 6/6 PASS 是独立复验（`post-release-2.0.40-executed.md` addendum）。`/api/health` 仍无 `browse` / `browser_pack_missing` 字段，pack 命中以文件 sha/版本与 L1 `browser.*` 真实调用证明，不声称未发布字段。
- 已发布构建的 `/api/health` 没有 `browse` / `browser_pack_missing` 字段；managed-pack 偏好须由进程路径与真实 `browser.*` 调用证明，不声称未发布字段。
- 受信签名器为本地重建并按 sha+字节 pin 的副本；跨主机/工具链的逐字节可复现未被证明（见 `review-trusted-signer-bump.md`）。
- 本机 IO 压力下的本地超时不是产品失败，也不作为 CI-green 证据；门禁以最终 SHA 的 attempt-1 CI run 为准。

## 8. 回滚边界

- 设备升级 forward-only：versioned install 保留 `current`/`previous`，无降级；异常以重新安装上一已签名版本处理。
- console 部署保留 `.bak-*` 二进制与旧 installer setup，按 `docs/console-deploy.md` 回退。
- 公共 canary 指针只能经 finalize CAS 更新，禁止手改产物/指针/锁；任何 Refusal 即停、不重试；GitHub tag/release 不可撤回，新 cycle 使用新 tag。
- browse flag 分阶段 `off → shadow → on`，回退只需调回 `shadow`/`off`，无需重装。

## 9. 证据索引（均在 `.superpowers/sdd/round36-release/`）

`release-2.0.40-finalize.md`（显式 state）· `ledger-2.0.40-release.md` · `finalize-config-2.0.40.json` + `.sha256` · `hold-smoke-2.0.40.{log,stdout}` · `evidence-2.0.40/release-final-{321ok4wi,usep_gmv}/` · `execute-{draft,finalize}-2.0.40.log` · `public-verify-2.0.40.{json,stdout}` · `postrelease-2.0.40.{leaves,pointer,httpverify,corrected,tag,deploy-gates}.json` · `release-2.0.40-tag-installer-draft.md` · `installer-2.0.40.{run,jobs,steps,draft}.json` + `.job.log` · `tag-2.0.40-{create-push,verify}.log` · `draft-2.0.40-*` · `trusted-signer-bump-2.0.39.{md,build.log,tests.log,verify.log,helper-verify.log}` · `review-trusted-signer-bump.md` · `finalize-authority-precheck.md` + `review-finalize-authority-precheck.md` · `fix-artifact-size-ceiling.md` · `fix-console-installer-cap.md` · `browser-pack-rehearsal.md` · `browser-pack-pipeline.md` · `panel-p2-followups.md` · `panel-390-occlusion-fix.md` / `panel-390-menu-occlusion-fix.md` / `panel-label-postfix-validation.md` · `a11y-gate-p0-lane-{a,b}.md` · `console-dist-rebuild.md` · `integrate-memory-guard.md` · `release-2.0.39-finalize-BLOCKED.md` / `ledger-2.0.39-release.md` · `release-2.0.38-finalize-BLOCKED.md` / `ledger-2.0.38-release.md` · `evidence-pack-2.0.40-v10.{md,tar.gz}` · `docs/release-notes-2026-12-04-2.0.39-blocked.md` · `deploy-2.0.40-executed.md` §7–§11（首轮 STOP 与 pack 恢复/L1/bridge）· `post-release-2.0.40-executed.md`（6/6 PASS addendum）· `postrelease-2.0.40b.{pointer,leaves,console,tag,httpverify}.*` · `browser-pack-recovery-2.0.40.{ps1,log,err}`（设备侧）· `docs/docs-addendum-2.0.40-deploy-pass.md`。
