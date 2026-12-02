# 2.0.31 发布记录（2026-12-03）

## 1. 摘要
2.0.31 走完 tag → CI → installer → draft → finalize 全链路，官方公共 canary 指针由 2.0.20 提升到
2.0.31 并完成最终复核：16/16 资产一致、签名链完整；两台设备与 9VH console 升至 2.0.31/canary。
本版修复仅在 CI 浏览器门禁测试驱动，不改变产品行为。

## 2. 来源与修复内容
- 源码 `af0bcc70aa4e3f55995f5bc32043cfda1db0456f`：`2cdee1c7` + `d77aac34` 两笔 cherry-pick，
  净补丁仅改 `scripts/device-ui-browser.mjs`（57+/7-）；CAS `update-ref` 后直推 main，未建 tag。
- 修复（均在测试驱动，无产品代码改动）：browser-gate target matching（真实 target 选择）、decoded
  data URL（`openedPageLabelMatches` 有界重复解码，支持双重编码）、CDP timeout（15 s → 45 s，
  消除 `Emulation.setDeviceMetricsOverride` 超时级联）、cast wait（`Workspace cast A` 交互与失败诊断）。
- 门禁：最终提交代码 `driver.exit=0`、`test result: ok`，66/66 cases + 37/37 interactions。

## 3. 发布产物
- GitHub release id `466773326`（finalize 后 `draft=false`/`prerelease=true`）；annotated tag
  对象 `509b3a4cc4bb8cec241666e30c549e2d824c557d` → peeled `af0bcc70…`。
- CI `46941570090`（attempt 1 success）；installer `46940953313`（attempt 1 因 CI 仍红在 authority
  门禁失败，唯一一次重跑后 attempt 2 success）。
- draft 16 资产全 `state=uploaded`；finalize attempt 5 修正 pubkey/源码根/证据目录后 HOLD smoke →
  draft → finalize 各一次 exit 0，`PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`，无 Refusal、锁已释放；
  陈旧 “not published” 文案已清除。

## 4. 公共渠道指针与签名链
- 指针 `https://console.saisi.online/installers/release-canary.json`：200 / 605 B，`version=2.0.31`、
  `channel=canary`，字节 sha256 `1b40fd320cbfd947866e98d9ca351b50ef90976790094b1fc7c627dfd718e33c`。
- 16/16 leaves HEAD 200 且大小匹配、7/7 sidecar；设备 exe 24,267,264 B，sha256 `659c04ef…07c0`。
- 链：READY → SHA256SUMS → 14 资产；pointer → device exe；pointer bytes → manifest。签名：5 个 exe
  sidecar 用 launcher key，release/inventory JSON 用 release key；`verify-artifact`/`verify-document` 16/16 PASS。

## 5. 设备与 console 升级
- 9VH92BJ：device + console 均 2.0.31；84T3LIN：device 2.0.31；CPH4KB2 离线（原 2.0.0）、未触碰。
- 两机 `update.json` 改为官方 HTTPS 指针（129 B，sha `aefead80…`），启动检查即 applied；
  `current.txt=2.0.31`、`previous.txt=2.0.24`，旧 exe/`.bak-2.0.24` 保留、`rolledBack: []`。
- 9VH console 2.0.24 → 2.0.31，落盘 exe sha `727c9808…160ac`；本地/公共 `/health` 与公共页 meta 均 2.0.31。

## 6. 升级机制
canary 设备每 `interval_s:3600` 拉公共指针 → 校验版本（更旧则 exit 4）→ 下载校验 SHA256/sidecar →
落 `versions\2.0.31` → 重启 `SummriseLaunch` 后 startup 应用；指针由 finalizer CAS 管理，人工不可改。

## 7. 已知限制与回滚边界
- Forward-only：无版本降级；故障 fix-forward（如 2.0.32）；隐藏 release 不收回已下载资产/CDN 缓存。
- `host_facts.update.current=2.0.19` 为陈旧展示字段，仅 cosmetic；以 `/api/health`/`current.txt` 为准。
- `events.jsonl` 无独立 update 生命周期事件；setup exe（93 MB）仅 HEAD 校验；CPH4KB2 细节来自 `/fleet`。
- 回滚：device 仅自动 health-fail 回 `previous`；console 可用 `.bak-2.0.24` 换回；指针/GitHub 不手工回退。
- **post-release fix（2026-12-02 已部署）**：9VH console 升至 2.0.31 时只换了 `summrise-console.exe`，`<data>\installer\`（`C:\SummriseConsole\installer\`）自 2026-11-08 起仍为 0.3.280–0.3.291，故 `/installer` 仍报 `0.3.291`（6,645,395 B，sha `0adcbd7c…5c34`）；route 每次请求按 mtime 选最新 setup，重启不会重填。已将官方 `SummriseSetup-2.0.31-canary.exe`（**93,378,003 B**，sha256 **119382e869476451846e3c05ee6e2ccf7c2d66209df4ada7e662ca1563f4fb5f**）stage 到该目录；`/installer` 现报 `version=2.0.31` / `filename=SummriseSetup-2.0.31-canary.exe` / `size_bytes=93378003` / `sha256=119382e8…fb5f`，`/installer/download` 下载校验一致，**无 console 重启**（pid 59860 不变）。预防：分支 `fix/console-installer-stage` 的 `8ff30b8c` 为 `scripts/stage-console-deploy.bash` 增加 `--installer-base/--installer-url/--installer-sha256`，待 review/整合；回滚=仅删除新 setup，mtime 选择器回退 0.3.291，旧 setup 保留。证据：`.superpowers/sdd/round36-release/console-installer-fix.md`、`installer-endpoint-stale.md`、`console-deploy-installer-fix.md`。

## 8. 验证命令
```sh
git ls-remote origin refs/tags/v2.0.31        # 509b3a4c… → af0bcc70
curl -sS .../release-canary.json | sha256sum # 1b40fd32…718e33c
sha256sum -c SHA256SUMS-2.0.31.txt
curl -sS https://console.saisi.online/health  # "version":"2.0.31"
type "C:\Program Files\Summrise\current.txt"  # 2.0.31
```

## 9. 证据
`.superpowers/sdd/round36-release/`: `finalize-2.0.31e.md`, `release-final-2.0.31.md`,
`public-verify-2.0.31.md`, `devices-2.0.31.md`, `console-2.0.31.md`, `signature-chain-2.0.31.md`,
`release-consistency-2.0.31.md`, `rollback-decision-tree-2.0.31.md`, `docs-2.0.31-sync.md`；
资产 `assets-2.0.31.json`/`inventory-2.0.31.json`/`SHA256SUMS-2.0.31.txt`；门禁 `panel-interaction-fix.md`。

## 10. 保留的失败 tag
v2.0.27/28/29 仍为 pushed annotated 失败记录，forward-only、未删未改；v2.0.31 为全新周期。

## 11. Post-release fixes (unreleased, target 2.0.32)

以下改动在 2.0.31 的 tag → CI → installer → draft → finalize 链路**之后**才进入 `main`；
未进入 2.0.31 已发布资产与公共 canary 指针，**尚未部署到任何设备或 console**。
已部署的 2.0.31 fleet（两台设备 + 9VH92BJ console）不受影响，无需回滚或重刷；这些内容归入下一版 2.0.32。

| 项目 | 源 commit → main commit | 状态（仅记证据支持的事实） | 证据 |
| --- | --- | --- | --- |
| host facts 显示正在运行的版本化安装，取代陈旧的 `update.current` cosmetic 展示字段 | `f936df49` → `f7abd870` | 已集成；review **APPROVE**；31 个 host 测试通过，fmt/clippy 全绿 | `.superpowers/sdd/round36-release/integrate-hostfacts-fix.md`、`review-hostfacts-fix.md` |
| console 部署脚本 installer staging：新增 `--installer-base/--installer-url/--installer-sha256`，按摘要校验官方 setup | `11788734` → `cf560cb7` | 已集成；review **APPROVE**（先前六项 finding 全关闭，仅余 1 项不阻塞 cosmetic nit）；独立 harness **30/30** 断言 PASS | `integrate-deploy-script-fix.md`、`review-console-deploy-installer2.md` |
| console busy 计时测试稳定化：等待 busy audit 信号而非 wall-clock sleep | `8846d25c` → `23c6594e` | 已集成；review **APPROVE**；实现者 **20/20**、集成后 3/3 目标测试 + **32/32** 模块测试、fmt 绿 | `integrate-console-busy-flake.md`、`review-console-busy-flake-fix.md` |
| `panel-workspace-files-diff` 浏览器门禁失败（`the diff request was not held in flight`） | 只做调查：`files-diff-failure-r9.md`（task-161） | 定性为 **test-driver 时序 flake**（CI 负载下 CDP `hold` 的 TOCTOU 竞争），非产品缺陷、非 `d77aac34`/`2cdee1c7` 回归；确定性 driver 修复 `dbd8ea7e` 位于 `fix/files-diff-hold` worktree，**pending integration**（未进 main） | `files-diff-failure-r9.md`、`implement-files-diff-fix.md` |

说明：§7 的 `/installer` 0.3.291 → 2.0.31 是 9VH92BJ 上**已部署**的人工 staging（2026-12-02）；
上表第二项修复的是部署脚本本身（防止下次升级再次漏 stage），两者不互相替代。四份集成/调查证据均已在等待窗口内落盘并纳入上表，无缺失项被当作已集成。

相关提交：[f7abd870（host facts）](https://github.com/SilasVale/summrise/commit/f7abd87024842a2928e6a6f051842df72a1023b9)、[cf560cb7（deploy staging）](https://github.com/SilasVale/summrise/commit/cf560cb7ef99574e966f9c2d647a4b5f9e3be29e)、[23c6594e（busy flake）](https://github.com/SilasVale/summrise/commit/23c6594eae67f79e4c6ed81197d533306eb3cbb8)。
