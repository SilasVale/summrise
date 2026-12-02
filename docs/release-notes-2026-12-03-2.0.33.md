# 2.0.33 发布记录（2026-12-03）

## 1. 摘要
2.0.33 canary 于 2026-12-02 走完 fallback 实现/评审/整合 → tag → CI → installer → draft → finalize → 设备/console 升级。
本版核心是 finalizer 传输回退：github.com web 资产下载被墙时，仅对 `TransportRefusal` 改走同一已固定 release 的
`api.github.com/assets/<id>`（`Accept: application/octet-stream`），重验 size/sha 并写 `public-asset-source.json` 审计证据；
same-host proof 与非 transport 失败仍 fatal，信任边界不变。随版还含 files-diff TOCTOU flake 修复（tag v2.0.32 后合入 main），
基线为 2.0.32（指针 `cca98501…6e96`）。一次 finalize 即成功，指针单向提升到 2.0.33，两台设备与 9VH console 均升级。

## 2. finalizer fallback：实现 / 评审 / 整合
- 实现（task-191）：`scripts/finalize-release.py` 新增 `TransportRefusal`、`count_redirects`、`download_asset`；`public_asset`
  仅捕获 `TransportRefusal`，按 pinned `before['release']['assets']` 的 name→id 走 API，强制 size/sha，并在 promote 前写
  `public-asset-source.json`。测试 13/13 OK（7 原有 + 6 新增），无 token 泄漏。实现 commit `9eb5584b…`（分支 `fix/finalizer-transport`）。
- 评审（task-192）：**APPROVE**，7 项安全属性逐条通过（transport-only 触发、pinned asset id、size/sha、证据先落盘、
  same-host proof 未改、token 不泄漏、redirect allowlist 不变），13/13 独立重跑 OK；见 `review-finalizer-fallback.md`。
- 整合（task-193）：cherry-pick 到 main 得 `b0621103b38087acd66e0723dcb60f8e51dd37d7`（2 文件，214+/7−），13/13 OK；
  CAS FF main + push（direct 成功），`ls-remote` 验证 remote。未 tag；见 `integrate-finalizer-fallback.md`。

## 3. 发布事实（measured）
- 源码基线 `b0621103b38087acd66e0723dcb60f8e51dd37d7`（冻结 main，tag peeled）；上一版 2.0.32 = `2d11ea92…`，
  前指针 = `cca98501b9c777d1a7fbd4b1d24810552607941536fd7ec9be6b5aab7bed6e96`。
- tag `v2.0.33`：annotated 对象 `0becaa9d14abf56f6444f83a0c031a409656b8af` → peeled `b0621103…`；direct push 超时，
  relay 推标签成功，API 验证 object/peeled 一致。
- CI `ci.yml` run `46989000961`：push/main，attempt 1 `completed/success`，5 jobs，0 failed steps。
- installer `installer.yml` run `46991374596`：push/v2.0.33，attempt 1 success，0 failed steps（未用唯一一次 rerun）。
- draft id `467026873`：16 资产全 `state=uploaded`，`draft=true`（tag 后冻结 main）。
- finalize：HOLD smoke（未执行）→ 单次 draft `DRAFT_VERIFIED` → 单次 `--execute --phase finalize` →
  `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`，`pointer_last=true`；无 Refusal、无重试。GitHub release `467026873`
  `draft=false`/`prerelease=true`/`published_at=2026-12-02T23:28:14Z`，16 assets。
- API fallback 证据：`.superpowers/sdd/round36-release/evidence-2.0.33/release-final-fhks4sii/public-asset-source.json`
  共 16 条，**11 `endpoint=api`**
  （pinned asset ids，`redirect_hosts=["release-assets.githubusercontent.com"]`，redirects=1）+ 5 `endpoint=web`；
  web 下载失败未中止 finalize，size/sha 全匹配。
- 指针：`https://console.saisi.online/installers/release-canary.json` 605 B，version 2.0.33，sha256
  `2b41e1798c3f2181b376c8c8edc0b89c5481553428816ed4800f69025eeeb21c`（自 `cca98501…` 单向提升），device exe
  24,283,136 B sha `c564845d4ab1f961a93c6d0588ec0169199b6ad4254fa17d05476159be94f7c3`。
- 16/16 leaves HEAD 200 且尺寸匹配（base `https://console.saisi.online/installers/releases/v2.0.33/canary/`）；
  READY → SHA256SUMS → 资产、指针 → device exe 哈希链完整，7 个 sidecar 全在。

## 4. 设备 / console / installer staging
- DESKTOP-9VH92BJ 与 84T3LIN：device 2.0.32 → **2.0.33/canary**（官方 HTTPS 指针，各一次重启），
  `current/previous` = 2.0.33/2.0.32，`rolledBack: []`，`host.facts.update.current`=2.0.33，服务 RUNNING；
  DESKTOP-CPH4KB2 离线 2.0.0 未触碰。
- 9VH92BJ console：公共 exe sha `3c255acf…232b3d5` 一次换入，备份 `.bak-2.0.32`；本地/公共 `/health`、
  `/fleet`、页面 meta 与 `/installer` 均为 2.0.33。
- installer staging：`SummriseSetup-2.0.33-canary.exe`（93,370,213 B，sha `9583c316…8f8c8b`）stage 到
  `C:\SummriseConsole\installer\`，`/installer` 报 2.0.33。
- 公共未认证验证：pointer、16 leaves、5 downloads、4 console endpoints 全 PASS，0 5xx，无 2.0.32 活跃版本残留。

## 5. 验证命令
```sh
git ls-remote origin refs/tags/v2.0.33                                   # 0becaa9d… → b0621103…
curl -sS https://console.saisi.online/installers/release-canary.json | sha256sum  # 2b41e179…eeeb21c
curl -sS https://console.saisi.online/health                             # "version":"2.0.33"
```

## 6. 证据
`.superpowers/sdd/round36-release/`: `implement-finalizer-fallback.md`、`review-finalizer-fallback.md`、
`integrate-finalizer-fallback.md`、`execute-2.0.33.md`、`finalize-2.0.33.md`、`public-verify-2.0.33.md`、
`assets-2.0.33.json`、`public-verify-2.0.33.json`、
`.superpowers/sdd/round36-release/evidence-2.0.33/release-final-fhks4sii/public-asset-source.json`。
