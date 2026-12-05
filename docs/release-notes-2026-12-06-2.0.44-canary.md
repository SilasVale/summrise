# 2.0.44 canary 发布说明（2026-12-06）

> 状态：**PUBLISHED（canary / pre-release）**。源为冻结的 `main` `be0b2af11150d7e57e2422a210db4e6aaae61e6f`；annotated tag `v2.0.44`；公共 canary 指针 sha256 `7a0e05f7fe44f540177700e18521346ad324c084c0c6bd6f91416a6f459bedde`。总索引见 [RELEASE.md](RELEASE.md)；本文件是发布说明，不是计划。

## 头条：VERSIONINFO 已随所有发布 EXE 落盘 / VERSIONINFO embedded

2.0.43 的真机 wire evidence 暴露了一个缺口：所有已安装的 Rust EXE 的 `FileVersion` / `ProductVersion` 均为空（`wire-evidence-2.0.43-9VH92BJ.md:20`）。本版由 `0cfe24cc`（PR #110, `feat/win-versioninfo`）在 Windows 构建中把 `SUMMRISE_BUILD_VERSION` 编成 RT_VERSION 资源；`2.0.44.0` 现在出现在**每个发布的可执行文件**上。真机复核（本轮 wire kit 的 §(a)）：

| 设备 | 权威资产路径 | FileVersion | ProductVersion | 结果 |
|---|---|---|---|---|
| DESKTOP-9VH92BJ | `C:\Program Files\Summrise\versions\2.0.44\summrise-device.exe` | `2.0.44.0` | `2.0.44.0` | PASS |
| DESKTOP-84T3LIN | `E:\Program Files\Summrise\versions\2.0.44\summrise-device.exe` | `2.0.44.0` | `2.0.44.0` | PASS |

根目录常驻 EXE（`summrise-device.exe` 等）的 `VersionInfo` 仍为空、`desktop\SummriseDesktop.exe` 仍为陈旧的 `2.0.19.0`：二者**不是**本次发布的 Rust 资产，不构成回归。wire kit 的 §(a) 门按发布资产部署（`versions\2.0.44\summrise-device.exe`）定义，未改动任何比较逻辑，只适配了版本 pin。

The 2.0.43 wire capture found empty `FileVersion`/`ProductVersion` on every installed Rust EXE. This canary stamps `2.0.44.0` into every released EXE's RT_VERSION resource; both reachable devices now report `FileVersion`/`ProductVersion` = `2.0.44.0` on the authoritative `versions\2.0.44\summrise-device.exe`. Root runtime copies and the Electron desktop EXE are not release assets and are unchanged.

## 自 2.0.43 以来的合并 / merges since 2.0.43

| PR | 合并提交 | 内容 |
|---|---|---|
| #109 | `9a2b2ba3` | 200% zoom a11y 断言去随机化（zoom determinism） |
| #111 | `bf4ea549`, `94d9335a` | S5 P2 四处视觉缺口收口与页面产物重建 |
| #112 | `b254c656`, `28652884` | pty 退出投影竞态修复与测试替身补全 |
| #113 | `c5623857`（合并 `be0b2af1`） | 手机宽度下 browser-acceptance 布局竞态修复（acceptance determinism） |

另含上文头条的 #110（`0cfe24cc`，VERSIONINFO）。**CRL / 可配置限流本版不做，hold 到 2.0.45。**

## 部署与验收 / deployment and acceptance

- console：`DESKTOP-9VH92BJ` 上 `2.0.44` 单 swap；`.bak-2.0.43` 回滚副本保留；public `/health` 与页面 meta 均为 `2.0.44`。
- 设备：`DESKTOP-9VH92BJ` 与 `DESKTOP-84T3LIN` 均为 `2.0.44 / previous 2.0.43`，版本化 device EXE sha256 `10998f33…`，浏览器 pack sha/size 未变；`DESKTOP-CPH4KB2` 离线、未升级。
- 验收：`verify-release --version 2.0.44` **41 PASS / 0 FAIL**；wire 契约 §(a)–(d) 两台设备全 PASS，§(d) 唯一可精确比较项 `versions\2.0.44\summrise-device.exe` 与发布资产逐字节一致，其余为 NON-COMPARABLE / NO-MANIFEST-ENTRY。
- 偏差（如实记录，不补做）：84T 的 pack-move-before-stop 与 ApiError `browser_pack_missing` 演练**未执行**——launcher 在门限之前已自应用到 2.0.44；详见 phase-3b / phase-3c evidence。`SUMMRISE_OPS_STREAM` 仍默认关闭，本说明不主张帧通道运行时启用。
