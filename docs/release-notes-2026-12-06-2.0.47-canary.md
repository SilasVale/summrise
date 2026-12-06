# 2.0.47 canary 发布说明（2026-12-06）

> 状态：**PUBLISHED / 已发布（canary / pre-release）**。本文由 docs lane 依冻结草稿写成；只有发布动作才能产生的值已按 tag / installer / draft / finalize / verify / deploy 的发布实况逐项填实，渠道 channel `canary`。草稿 `E/round18/release-notes-2.0.47-draft.md`、计划 `E/round18/release-2.0.47-plan.md`；`E/` = `.superpowers/sdd/round36-release/`（本地草稿证据，不属于发布文档树）。总索引见 [RELEASE.md](RELEASE.md)；本文是发布说明，不是计划。
> 冻结源 `99392dd749fcd360ddd81f878a5be1a6f3bf85a4`；annotated `v2.0.47` tag 对象 `197d6de4b7d24c0ed0787e37505beeea71cb5bec`（peeled = source，未签名（tag 实况））；公共 canary 指针 sha256 `f8bf19708260c606b83d4af7a4b95398b78c3aa0cd2e0c219ab62ceb1f56293c` / 字节 `605`；CI `47652501242`、installer `47666873200`、draft `471338773`、finalize `E/evidence-2.0.47/release-final-t16ppcvn/`。

## What changed / 变更内容

### CI flake 处置

- **现状清单（as-of `f1efa2f8`；#120/#121/#122 合入后无更新）**（`E/round18/ci-flake-inventory.md:1,8`, §3）：最近 20 次 main run 中 11 次至少一个失败 attempt；FLAKE-CONFIRMED 3 个测试——`runs_exit.rs:255` 的 shutdown/SIGTERM（`a_real_device_sigterm_leaves_no_orphan_and_closes_the_pending_row`、`an_interrupted_run_is_unknown_after_restart`，同 SHA rerun 绿）、`http::tests::device_ui_browser_acceptance`（3 次失败，其中 2 次由同 SHA rerun 证明）；`panel_terminal_read_exposes_a_real_temporary_pty_exit` 为 FLAKE-SUSPECT（不是 CONFIRMED）；其余 7 个为 UNKNOWN。
- **处置**：本版发布 CI run `47652501242` 在冻结源 `99392dd7` 上 **attempt-1 5/5 success**，**没有使用 rerun-once 政策**，也没有书面 flake 处置；清单中的开放 flake 并未因此消失，逐项见 Known limitations（`E/round18/release-2.0.47-execution-ledger.md:17`, `E/round18/ci-flake-inventory.md`）。**本说明不声称 flake 已修。**

### `verify-release.sh` wrapper P2（指针文件名）

- 修复分支 `fix/r18-verify-wrapper-p2`，commit `aacbf94d`（`E/round18/verify-wrapper-p2.md:1-6`）：先试通用名 `release-<channel>.json`（扁平根目录行为不变），失败再试版本化名 `release-<version>-<channel>.json`；不再用 `curl -f` 吞掉 HTTP 状态码，失败时列出两个 URL 与最后状态码；`verify-release.py`（41 项语义）零改动。
- 合入 `$MAIN` 的状态：**merged**（PR #123，merge commit `b3df3342`；`git merge-base --is-ancestor b3df3342 origin/main` rc=0）。分支 commit `aacbf94d` 因 rebase 不是 main 祖先（rc=1），但 `git diff aacbf94d b3df3342 -- scripts/verify-release.sh` 为空 = 内容一致（`E/round18/release-2.0.47-execution-ledger.md:26`）。
- 对 2.0.47 的实际运行：**rc 0**（6 项：5 ok / 1 warn / 0 fail；warn = setup 已提供但未检查 installer trust），运行的是合并版脚本（sha256 `dac6826a…`，从 `r18-verify-wrapper` worktree 运行，因为主 checkout 当时仍是 #123 之前的脚本）；语义仍以 Python 验证器为准（`E/round18/verify-2047.md:15,37-43`）。

## C6 recovery-gap disclosure（沿用 2.0.46，未改动）

本版不改变 C6 行为。以下为 2.0.46 发布说明节选（省略证据引用与末句；完整原文见 `E/published-fetch/release-notes-2026-12-07-2.0.46-canary.md.published:8,10`）；其中“本版唯一一处用户可见文案变化”只对 2.0.46 成立：

> 本版把 C6 recovery gap 从「console 无配对即无痕迹」改为可披露：设备在断链后第一帧携带自己实测的顶层 `channel_gap_ms`；控制台据此在读取时派生 `last_outage={away_ms,back_at_ms,source}` 并加到 `/fleet` 与 `/fleet/:id`，优先级 console 配对 > device 实测 > journal，不估算、不改 audit 行；Web 用既有 `.recovery-line` 渲染 `back after N` 并附 `data-recovery-source` 标明来源。
>
> English: the device's own measured gap now reaches the fleet when the console never wrote the `device.left` that pairs a rejoin. The first frame after a measured loss carries a top-level optional `channel_gap_ms`; the console derives `last_outage={away_ms,back_at_ms,source}` at read time on `/fleet` and `/fleet/:id` with precedence console pair > device measurement > journal, with no estimate and no `audit.jsonl` change. The web renders one honest `back after N` line with `data-recovery-source` attribution.

2.0.47 的 wire §(e) 只复核形状合法：两机 **PASS E1–E5** + negative control refused；见证是 console swap 诱发的（9VH `away_ms=1065` / back `1796582790596`，84T `away_ms=1108` / back `1796582790298`，`source=device`），**不是自然 gap**。41 m fixture-fed 的 DOM 快照本轮 **UNVERIFIED**（设备无浏览器驱动），不宣称 live natural（`E/round18/wire-2047-exec.md`）。

## Verification / 验收

Expected `VERSIONINFO 2.0.47.0` on all five released EXEs（根常驻 EXE 不属发布资产、无版本资源（与 2.0.46 相同）；setup 的严格 4 段字符串 checker 已知会 mismatch）：

| exe | expected FileVersion/ProductVersion | observed |
|---|---|---|
| `SummriseSetup-2.0.47-canary.exe` | `2.0.47.0` | `raw checker 2.0.47（无 2.0.47.0 字符串字面量，严格 --expect 报 mismatch）；sha 12cfdde5…41c9 == 发布资产；84T 未单独验证` |
| `summrise-launch-2.0.47-canary.exe` | `2.0.47.0` | `root runtime exe VersionInfo 为空（与 2.0.46 相同，不是发布资产）` |
| `summrise-device-2.0.47-canary.exe` | `2.0.47.0` | `versioned exe 2.0.47.0（9VH 与 84T，W-02/W-11）；root runtime exe VersionInfo 为空` |
| `summrise-console-2.0.47-canary.exe` | `2.0.47.0` | `root runtime exe VersionInfo 为空；运行中的 console /health 与 page meta 均为 2.0.47` |
| `summrise-shell-2.0.47-canary.exe` | `2.0.47.0` | `root runtime exe VersionInfo 为空` |

- **Wire §(a)–(e) per device（9VH92BJ, 84T3LIN）**：§(a)–(e) PASS，E1–E5 PASS + negative control refused（W-13/W-14）。9VH 26 行：**24 PASS / 2 FAIL**（W-18 F-3、W-20 F-5，均为 §(f)）；84T 26 行：**25 PASS / 1 N/A / 0 FAIL**。O1 不在 2.0.47，§(f) flag matrix 不是本版门禁；9VH F-3 FAIL 的原因是 `SUMMRISE_OPS_STREAM=local` 设在其 Machine 环境（84T 未设，返回 503 `ops_disabled`），窗口内未改任何 flag（`E/round18/wire-2047-exec.md:3-5,41-43`）。
- **`verify-release.py --version 2.0.47`**：run 2（git-only env）**41 PASS / 0 FAIL**、verdict `PASS`、rc=0；run 1 为 **35 PASS / 4 FAIL**（39/41 executed），4 个 FAIL 全部是 `C-git` 的 `git ls-remote timed out`（GitHub 当时不可达，属环境而非 2.0.47 内容），补充 `git ls-remote` 单独运行 EXIT=0（`E/round18/verify-2047.md:8-15,50-56,135-136`）。
- **`verify-release.sh 2.0.47`**（wrapper）：**rc 0**，6 项 5 ok / 1 warn / 0 fail（warn：setup 已提供但未检查 installer trust）；证据 `E/evidence-2.0.47/verify/verify-release-wrapper-2.0.47.log`。
- **Console 9VH 单次 swap 2.0.46→2.0.47**：建 `.bak-2.0.46`（`9373765b…a19a`，9,228,800 B），live leaf `86736dbe…ab41` / 9,228,800 B；loopback + public `/health` 2.0.47，page meta 2.0.47，2.0.46 残留计数 0；**rollback NO**，0 FAIL，2 行 UNVERIFIED by design（V-12 可选 `/installer` 返回 401；V-13 `local` 腿需 operator 批准 + restart）。证据 `swap-2.0.47.log` 与 `E/evidence-2.0.47/console/`（`E/round18/console-2047-swap.md:9,44-56`）。
- **设备应用（9VH + 84T）**：自动更新到 2.0.47（84T **17:29:41Z**、9VH **18:19:25Z**，各自 verdict `ok`）；`current/previous = 2.0.47/2.0.46`（两机，W-06）；9VH `update.applied` 恰好 1 次、`rolledBack=[]`、窗口内没有新的 update/rollback（PD-05）；两机 health `ok/2.0.47/canary`，`browse.mode=off`（W-07）。**本说明不声称手工 `sc.exe stop` 次数**：设备在窗口前已由自动更新应用 2.0.47，执行表的 race branch 不对已 2.0.47 的设备执行 stop（`E/round18/soak-2.0.47.md:9-10`, `E/round18/console-2047-deploy-checklist.md` PD-05）。
- **CPH4KB2**：`offline/unupgraded, fleet version 2.0.0, not part of this release`（console swap V-08；soak 第 7 轮 `/fleet` 同为 3 devices / 2 online）。
- **Soak（只读，7 轮 × 5 min = 30 min，17:58:37–18:28:53Z）**：**SOAK-GREEN**；指针 605 B、sha256 不变、version 2.0.47；16/16 mirror assets 每轮 HEAD 200 且 **0 size mismatch**（baseline `release-final-t16ppcvn/mirror-stage.json`）；`/fleet` 3 devices / 2 online，9VH+84T 2.0.47 online；console `/health` 7 轮均为 2.0.46（swap 在 soak 之后），uptime 单调无 restart；home/work 页面 200 且字节不变。**注意：实际窗口 30 min，未达草稿计划的 ≥60 min**（`E/round18/soak-2.0.47.md:3-5,32-35,51-61`）。
- **证据包**：`evidence-pack-2.0.47-v1.tar.gz` + `.sha256`；tar sha256 `e4f67cca…ef605`，279 members / 538,137 B；`SHA256SUMS` **278/278 OK**、**0** absolute/`..` 路径、masking 扫描 CLEAN（`E/round18/evidence-pack-2047-build.md:11-13,135-140`）。
- **84T live pack-move + `browser_pack_missing` 演练**：独立 ops 验证，**不是发布 gate**；两机 `browse.mode=off`，2.0.47 上未重跑。2026-12-06 的 broker-on 演练记录（verdict PASS，含 1 个记录 FAIL 经 rollback R 解决，设备留在 `mode=off`/2.0.46）见 `E/round18/drill-84t-result.md`，不作为 2.0.47 的 pack-move 证明。

## Known limitations / 已知限制与说明

- **CI flakes 仍开放**：`device_ui_browser_acceptance` 为 P1（#121/#122 browser-gate 修复已合入 main，但仍未消除、无绿色 rerun 证明，尚有两个开放修复分支 `fix/browser-acceptance`、`fix/browser-acceptance-final-panel`）；`runs_exit` shutdown/SIGTERM 的 #120 修复已合入但未验证；pty-exit 为 FLAKE-SUSPECT；本版未批准 rerun-once 政策（发布 CI 本身 attempt-1 5/5）（`E/round18/ci-flake-inventory.md:62-90`）。
- **9VH §(f) F-3/F-5 FAIL**：`SUMMRISE_OPS_STREAM=local` 设在其 Machine 环境，`/ops/frames` 返回 501 `upgrade_required` / WS 101 而非 503 `ops_disabled`；84T 未设，行为符合预期。窗口内未改 flag；O1 不在 2.0.47，这不构成本版的功能声明（`E/round18/wire-2047-exec.md:84-88`）。
- **Soak 窗口 30 min**：实际 7 轮 × 5 min，不是计划的 ≥60 min；SOAK-GREEN 只覆盖该窗口。
- **CPH4KB2 离线 2.0.0**：不升级、不等待、不阻塞；只记录。
- **无自然 41 m 见证**：只有 console swap 诱发的 ~1 s 见证与 fixture-fed 渲染证明，DOM 快照 UNVERIFIED；不宣称 live natural（`E/round18/release-2.0.47-plan.md` §1 S7）。
- **84T `browser_pack_missing` 演练不在 2.0.47 上**：`browse.mode=off` 于两机；独立窗口的 broker-on 记录见 `E/round18/drill-84t-result.md`，不当作 2.0.47 的 live pack-move。
- **Windows runtime behaviour is not exercised on the Linux host**：只做 Windows target 交叉编译，没有 Windows 运行时/设备实测（`E/round18/role-lease-eval.md:10`）。
- **VERSIONINFO 限制**：根常驻 EXE 无版本资源；setup 只有 raw 字符串 `2.0.47`，严格 `--expect 2.0.47.0` 报 mismatch；84T 的 setup 未单独验证。
- **Console 两行 UNVERIFIED by design**：V-12 可选 `/installer`（401，需 operator token）与 V-13 `local` 腿（需 operator 批准 + restart）。
- **发布过程的三次恢复**（不影响最终值，但记录在案）：installer attempt 1 失败 `authority source SHA differs` → run `47666873200` attempt 2 成功；finalize wrapper 在公共资产复验时 900 s 超时 → 用 finalizer 自己的 `MirrorClient.promote` 完成指针 CAS（HOLD OK、draft 阶段校验通过）；PR #129 曾把 main 推过 release commit，main 被 force-restore 回 `99392dd7`（`E/round18/release-2.0.47-record.md:31-34`）。
- **O1 不在 2.0.47**：`POST /ops/takeover` 契约冲突未解决（`E/round18/ROUND-18-BRIEF.md:26`）。

## Upgrade notes / 升级说明

- **Console**：9VH 2.0.46→2.0.47 单次 swap，先确认 `.bak-2.0.46` 不存在再建；loopback + public `/health` 与页面 meta 均 2.0.47，2.0.46 残留计数 0；rollback 未使用（`E/round18/console-2047-swap.md:9,44-56`）。
- **Devices**：仅前向 2.0.46→2.0.47，由设备自己的更新 tick 应用（84T 17:29:41Z、9VH 18:19:25Z，verdict `ok`）；release lane 不做 pack move、不 `sc start`（`E/round18/soak-2.0.47.md:9-10,37-39`）。
- **Rollback**：指针 previous 为 2.0.46 raw 605 B / sha256 `ec18e86c65dd9974708178f2b9c1452e26a935f6ac2e22a4720760610c01f00a`；console 由 `.bak-2.0.46` 恢复；设备 forward-only，只能 fix-forward 或 revocations（`E/round18/release-2.0.47-plan.md` §6）。
