# 2.0.45 canary 发布说明（2026-12-06）

> 状态：**PUBLISHED（canary / pre-release）**。源为冻结的 `main` `616d08e893a39ab0bbca33a1baf5c98426e7755f`（PR #114，CRL / `feat/crl-r13`）；annotated tag `v2.0.45` 对象 `934540373dfe0121267d921c6e26a8b49a308a31`，未签名，peeled = source；公共 canary 指针 sha256 `d9b1266b4f525a837b9fe51c84068a0b79201c4f2fabe0a22fc3143d4c14fa18`。总索引见 [RELEASE.md](RELEASE.md)；本文件是发布说明，不是计划。

## 头条：客户端可见的运行限制披露（CRL）已上线 / Headline: client-facing run-limit disclosure shipped

本版从 2.0.44 held 的 CRL 转为发布内容（PR #114）。设备 `runs.exec` 的 guide / description 与控制台的 `runLimitDetail` 共用同一组固定句子，逐字一致，解析后的变体为 `dedupe=durable512 / exit=supervisor / worker=typedRefusal`。控制台只在 `RunForm.tsx` 的 `data-run-limit="form"` 与 `RunsPage.tsx` 的 `data-run-limit="history"` 两处渲染，不存在第二套 caveat。

- **已接受的运行只在本机启动周期内有效、不保证退出后仍可读取**：答案不是 exit-durable；在观察到终态或 `runs.get` 的历史行之前，结果尚未记录。
- **未知结果不算成功也不算失败**，更不代表零退出码；不要重跑来试探，应查 run id。
- **重放（replay）只是指向原运行**，不携带退出码，不是新结果。
- **完成记录位于 `runs.get`**；未见到该行之前，界面上的内容不是持久结果。
- 去重是有界的 512 行设备侧摘要账本；最旧行被淘汰后，重试仍可能启动第二个带副作用的进程。优雅停机会在有界期限内回收 worker 并把未结束运行标记为 `interrupted`（无退出码）；强制退出或超时仍只能得到 interrupted 记录，永不声称观测到成功，且已写入的内容不会回滚。worker 线程创建失败时设备停止子进程并拒绝调用，不会返回没有属主的 accepted 答案。

English: the one stable sentence set is carried verbatim from `device/core/src/capabilities/runs.rs` and `device/console/web/src/runHonesty.ts` into the device guide/description and the two console surfaces (`data-run-limit="form"`, `data-run-limit="history"`). Accepted runs are boot-scoped and not exit-durable; an unknown result is never a success, a failure, or a zero exit — do not run it again to find out, check the run id instead; a finished record lives in `runs.get`. Resolved variant: `dedupe=durable512`, `exit=supervisor`, `worker=typedRefusal`. CI run `47584273276` (console-web step 8 `runHonesty.test.ts` 9 tests PASS; step 10 browser-gate PASS) and installer step 6 `build-web.sh --check` prove the committed `dist/index.html` matches the source; the console EXE contains the exact contract sentence (5 UTF-8 hits). The `check-run-limits` gate is a contract/static gate, not an installer step.

## VERSIONINFO 已验证 / VERSIONINFO verified

`--expect 2.0.45.0` 的 checker 来自带 tag 的提交（`git show 616d08e8:scripts/check-windows-versioninfo.py`），4/4 PASS：launch / device / console / shell 均为 `FileVersion=2.0.45.0`、`ProductVersion=2.0.45.0`。真机 wire §(a) 复核：

| 设备 | 权威资产路径 | FileVersion | ProductVersion | 结果 |
|---|---|---|---|---|
| DESKTOP-9VH92BJ | `C:\Program Files\Summrise\versions\2.0.45\summrise-device.exe` | `2.0.45.0` | `2.0.45.0` | PASS |
| DESKTOP-84T3LIN | `E:\Program Files\Summrise\versions\2.0.45\summrise-device.exe` | `2.0.45.0` | `2.0.45.0` | PASS |

根目录常驻 EXE 的 `VersionInfo` 仍为空、`desktop\SummriseDesktop.exe` 仍为 `2.0.19.0`：二者不是本次发布的 Rust 资产，不构成回归。

## 自 2.0.44 以来的合并 / merges since 2.0.44

| PR | 合并提交 | 内容 |
|---|---|---|
| #114 | `616d08e8` | CRL：设备 `runs.*` 描述、控制台 run-limit 披露、静态一致性门与重建后的 `dist/index.html` |

## 部署与验收 / deployment and acceptance

- console：`DESKTOP-9VH92BJ` 上 2.0.44 → 2.0.45 单次 swap；先确认 `.bak-2.0.44` 不存在，再由当前 leaf 复制生成并校验 sha（`ac7f5d05…` / 9,201,664 B），`.bak-2.0.43` 保留不动。loopback 与 public `/health`、页面 meta 均为 `2.0.45`，`2.0.44` 残留计数 0。回滚指令保留：`/end` + `taskkill` + 从 `.bak-2.0.44` 恢复 + `/run`（本版未使用）。
- 设备：`DESKTOP-9VH92BJ` 与 `DESKTOP-84T3LIN` 均为 `2.0.45 / previous 2.0.44`，版本化 device EXE sha256 `e6080735a337ed6eaf93ba253bac8ec393aed07922bf2327b681c03a2f9fd6d7`、25,843,200 B，浏览器 pack sha/size 未变；`DESKTOP-CPH4KB2` 离线、未升级。
- 验收：`verify-release --version 2.0.45`（git-only proxy，资产 GET 直连 HTTPS）**41 PASS / 0 FAIL**，verdict PASS；wire 契约 §(a)–(d) 两台设备全 PASS，§(d) 唯一可精确比较项 `versions\2.0.45\summrise-device.exe` 与发布资产逐字节一致，其余为 NON-COMPARABLE / NO-MANIFEST-ENTRY。`verify-release.sh` 仍因期望通用 `release-canary.json`（实际为版本化资产）报 rc=1，记录为 P2 工具限制，Python verifier 为准。
- 偏差（如实记录，不补做）：84T 的 pack-move-before-stop 与 ApiError `browser_pack_missing` 演练本版 **N/A**——两台设备 `browse.mode=off`，无法在 84T 上产生该错误；未执行、未声称通过。若并行 lane 已在代码层证明 `browser_pack_missing`，以该证据为准；否则记为 unproven-on-device。`SUMMRISE_OPS_STREAM` 仍默认关闭，本说明不主张帧通道运行时启用。
