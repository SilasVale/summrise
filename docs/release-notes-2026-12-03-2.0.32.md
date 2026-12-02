# 2.0.32 发布记录（2026-12-03）

## 1. 摘要
2.0.32 canary 于 2026-12-02 走完 tag → CI → installer → draft → GitHub 发布 → 受控指针提升 → 设备/console 升级；
随版包含三项修复：host facts 显示当前运行版本（取代陈旧 `update.current` cosmetic 字段）、console busy 计时测试
稳定化、installer staging 部署脚本，其余为 docs。最终 16/16 资产字节一致，两台设备与 9VH console 升至 2.0.32/canary。
finalize 在“已发布、未提升指针”处因 github.com web 下载被墙而停止；经 API 等价验证 + 同一 trusted adapter
受控 CAS 提升恢复，全程无重试、无手改指针、无旧资产删除。

## 2. 发布事实（measured）
- 源码基线 `2d11ea92816e4c5c7b98796895b5bd5263257971`（冻结 main，tag peeled）。
- tag `v2.0.32`：annotated 对象 `ab2127ad269fc87b44d83822c4c07f48280f5a97` → peeled `2d11ea92…`；直推超时，relay 推标签成功。
- CI `ci.yml` run `46974772296`：push/main，attempt 1 `completed/success`，5 jobs，0 failed steps。
- installer `installer.yml` run `46979054076`：push/v2.0.32，attempt 1 success，1 job，0 failed steps。
- draft id `466959396`：16 资产全 `state=uploaded`；finalize 后 `draft=false`/`prerelease=true`，`published_at=2026-12-02T22:15:28Z`（GitHub 已公开）。

## 3. finalize 事故与受控恢复（如实记录）
- 唯一一次 authorized finalize：`--phase finalize` exit 1，`Refusal: HTTP transport failed`，发生在 GitHub publish 之后、
  指针提升之前；`failure.json` = `STOPPED` / `pointer_unchanged:true` / `no_old_files_deleted:true`。未重试。
- 根因：finalizer 的 `public_asset` 用 `fetch_public` → `http_transport` 直连
  `https://github.com/SilasVale/summrise/releases/download/v2.0.32/READY`，本机 30 s 超时（`HTTP=000`），
  属环境网络故障（github.com web 被墙），非配置/授权不匹配；same-host proof 与 mirror staging 均成功。
- 一次 resume 亦停止（`main/tag/source SHA differs`：main 已前进到 `776611db…`），在首个 authority 快照即止，
  未重跑 web 下载路径，也没有手动改指针或删锁。
- 恢复（Lead 授权 option 2）：`api.github.com/repos/SilasVale/summrise/releases/assets/<id>` +
  `Accept: application/octet-stream` 验证 **16/16** 资产（302 → `release-assets.githubusercontent.com` 签名 blob，
  最终 200，size/sha256 全匹配；字节未替换、未重签）；沿用同一 trusted revision-8 adapter `mirror_adapter.py`
  （sha `8d1014ee…`），经 `MirrorClient` 调 `promote_pointer(expected_previous=1b40fd32…,
  publication_receipt={state:PUBLIC_BUNDLE_VERIFIED, release_id:466959396, source_sha:2d11ea92…})` → `go=True`，单次成功。
- 指针从 `1b40fd32…e33c`（2.0.31）提升到 **2.0.32**：605 B，字节 sha256
  `cca98501b9c777d1a7fbd4b1d24810552607941536fd7ec9be6b5aab7bed6e96`（`cca98501…6e96`），public 与本地逐字节一致。

## 4. 资产、设备与 console
- `/var/lib/summrise/releases/v2.0.32/canary` **16/16 leaves**（name/size/sha256 全匹配 config）；公共 base
  `https://console.saisi.online/installers/releases/v2.0.32/canary/`；device exe 24,283,136 B，
  sha256 `24157272e2f4eaa352012320ad95bd0d1b56c2b2ab2d46a643de42bddea89e95`，GET 200。
- DESKTOP-9VH92BJ / DESKTOP-84T3LIN：device 2.0.31 → **2.0.32/canary**，`current/previous` = 2.0.32/2.0.31，
  `rolledBack: []`，服务 RUNNING；DESKTOP-CPH4KB2 离线（2.0.0）未触碰。
- 9VH92BJ console：公共 exe sha `73f896a3…05fb8edc` 一次换入，备份 `.bak-2.0.31`；本地/公共 `/health`
  与页面 meta `console-version=2.0.32`。
- installer staging：`SummriseSetup-2.0.32-canary.exe`（93,366,689 B，sha `119d706e…d01`）stage 进
  `C:\SummriseConsole\installer\`；`/installer` 报 2.0.32，`/installer/download` 200。
- 升级机制不变：设备每 `interval_s:3600` 拉官方 HTTPS 指针 → 验签/校验 → 重启 `SummriseLaunch` 应用；
  指针由 finalizer CAS 管理，人工不可改。

## 5. Post-tag：2.0.33 内容与残留缺口
- files-diff 测试驱动修复在 tag **之后**才进 main：`dbd8ea7e` cherry-pick 到
  `776611db30cd16f7c1d216b6bc9519ab3637a009`（`test(browser-gate): arm the diff hold before the trigger`），
  仅 2 个脚本文件（104+/11−）；**不属于 v2.0.32 已发布资产**，归入 2.0.33 内容。
- 残留缺口：finalizer web 下载传输加固（web 失败 → API assets `<id>` `octet-stream` fallback，校验 size/sha、
  记录证据来源，same-host proof 直连要求不变）列为下一轮设计/实现（task-189）；本次不扩信任边界。

## 6. 验证命令
```sh
git ls-remote origin refs/tags/v2.0.32                                   # ab2127ad… → 2d11ea92…
curl -sS https://console.saisi.online/installers/release-canary.json | sha256sum  # cca98501…6e96
curl -sS https://console.saisi.online/health                             # "version":"2.0.32"
```

## 7. 证据
`.superpowers/sdd/round36-release/`: `execute-2.0.32.md`、`finalize-2.0.32.md`、`finalize-2.0.32-resume.md`、
`pointer-promote-2.0.32.md`、`integrate-files-diff-fix.md`；资产/门禁 `assets-2.0.32.json`、
`api-download-2.0.32.json`、`pointer-promote-receipt-2.0.32.json`、`verify-promote-2.0.32.json`、
`fleet-upgrade-2.0.32.json`、`result-2.0.32.json`。
