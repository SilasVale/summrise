# 2.0.40 部署恢复 addendum（2026-12-04，操作恢复 PASS）

本 addendum 只补充 `docs/release-notes-2026-12-04-2.0.40.md` §6 的部署结果：首轮 STOP 是历史事实，
随后经**人工操作恢复**解除；这不是 auto-update 缺陷的产品修复。发布后复验为 **6/6 PASS**
（`post-release-2.0.40-executed.md` addendum，2026-12-04T10:49–10:51Z）。

## 1. 首轮 STOP（保留为历史）

10:03–10:31Z：console 9VH92BJ 已部署并核验 2.0.40；两台设备由 launcher 自主更新到 2.0.40
（9VH pid `56124` / 84T pid `19964`），但 `<install>\browser\current\chrome-headless-shell.exe`
均缺失、安装根递归搜索 0 命中（`browser_pack_missing`），判据 STOP；当时未做 L1 冒烟、bridge、
CPH4KB2，未 `sc stop/start`、未回滚。根因：in-place update 只替换 device exe/json
（`versions\2.0.40` 两文件），受管 Chrome for Testing pack 仅嵌在 setup 安装包中。

## 2. 操作恢复（10:38–10:48Z，非产品修复）

- 共同 pin：pinned URL 下载 CfT **158.0.8120.0** zip（129,166,143 B，fail-closed SHA-256
  `1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736`），解压得到
  `chrome-headless-shell.exe`（224,965,632 B，`--version` = `Google Chrome for Testing 158.0.8120.0`，
  sha256 **`b61a280fd7c690eb5d1d7f28bde3473ea1286c4657e96c5696aabafda94be665`**），按 installer
  布局以**同卷原子 rename** 落到 `<install>\browser\current\`。
- 9VH92BJ：`run-1796380714928-24` exit 0，`C:\Program Files\Summrise\browser\current\`，末行
  `RECOVERY_INSTALL_OK`。
- 84T3LIN：两次 transport drop + IPv4 修复后，detached `browser-pack-recovery-2.0.40.ps1`
  （`curl.exe -4 -fL --retry 2 --max-time 600`，`ZIP_SHA256` 匹配 pin），收尾 `run-1796381225412-35`
  以 `[System.IO.Directory]::Move` 原子重命名到 `E:\Program Files\Summrise\browser\current\`。
  期间只终止 3 个恢复脚本孤儿 PID，从未触碰 `SummriseLaunch`。

## 3. 恢复后验证（两机）

| 项 | 9VH92BJ | 84T3LIN |
|---|---|---|
| health / 版本 | `status:ok, version:2.0.40, pid:56124`，`update.outcome=applied/to=2.0.40/phase=idle`，`rolledBack=[]` | `status:ok, version:2.0.40, pid:19964`，同上 |
| pack 文件 | 224,965,632 B / sha `b61a280f…` / 158.0.8120.0 | 同左（`run-1796381225412-35`，`run-1796381267021-36` 列出完整 layout） |
| `browser_pack_missing` | `events.jsonl` **0** 命中（`run-1796381263344-26`） | **0** 命中（`run-1796381267021-36`） |
| L1 browser | `browser.open` → `browser-pack-2.0.40-OK`，`browser.eval` → 同值，`browser.close` true；首次成功、无 `ChromeNotFound` | `browser.open`/`browser.eval` → `browser-pack-2.0.40-OK-84T`；首次成功 |
| bridge / CPH4KB2 | — | 84T bridge 只读 PASS（`run-1796381155950-32`：7738 listen pid 25884、nginx 5568/20848、reverse 7736 pid 17192、task Ready/0 missed、`Test-NetConnection 100.74.250.98:7736` True）；CPH4KB2 仍离线（19d 16h，`device not connected`），未连接 |

## 4. 发布后 6/6 PASS 与边界

`post-release-2.0.40-executed.md`：item 1 指针两次 GET 一致/605 B/2.0.40/sha `5e09d2a0…2951`；
item 2 16/16 leaves + `READY=sha256(SHA256SUMS)`；item 3 tag `8bae35c0…`→`3e126e38`；
item 4 两机 2.0.40 + 受管 pack + L1（恢复后，原 FAIL 保留）；item 5 console 2.0.40/page meta/
`/installer` `92abbcd9…`/186,863,273 B；item 6 CPH4KB2 预期离线 + 84T bridge 只读。
已发布构建的 `/api/health` 无 `browse` 块，pack 偏好以文件 sha/版本 + 真实 `browser.*` 调用证明。

**产品缺陷仍open**：in-place auto-update 不交付 pack；修复由 task-555 跟踪，目标 **2.0.41**
（update 必须交付/安装 pack）。设备侧现状为人工恢复，不得据此宣称自动更新已修复。

证据索引（`.superpowers/sdd/round36-release/`）：`deploy-2.0.40-executed.md` §7–§11 ·
`post-release-2.0.40-executed.md` · `postrelease-2.0.40b.{pointer,leaves,console,tag,httpverify}.*` ·
`browser-pack-recovery-2.0.40.{ps1,log,err}`（设备侧）· `evidence-pack-2.0.40-v10.{md,tar.gz}`。
