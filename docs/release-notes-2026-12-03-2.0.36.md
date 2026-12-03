# 2.0.36 发布记录（2026-12-03，最终事实）

本文件取代此前「发布事实待证据」的草稿：以下每项都取自 `.superpowers/sdd/round36-release/`
中的实测证据，未执行或未合入的事不写。实际发布源是 `origin/main` =
`79f84087fd34feb22dc323029a985ee07d30f398`（tag `v2.0.36`）；本地 `main` ref 仍停在
`936e9d01`，那不是发布源。

## 1. 发布事实（实测）

| 项目 | 最终值 |
|---|---|
| tag / source | annotated `v2.0.36`，tag object `1dc2d2f8407fa3baf6e7162f9866d23356f4709e`，peeled `79f84087fd34feb22dc323029a985ee07d30f398`（与预期 main 一致） |
| CI | ci.yml run [`47162853829`](https://github.com/SilasVale/summrise/actions/runs/47162853829) 在 `79f84087` 上 `completed/success`，5/5 jobs 成功，17:40:37Z 完成 |
| installer | installer.yml run [`47165359158`](https://github.com/SilasVale/summrise/actions/runs/47165359158) 由 tag 触发，单个 Windows-installer job 成功，17:57:56Z 完成 |
| draft / 发布 | release `468135786`（`tag_name=v2.0.36`，先为 draft，共 **16 assets**）；`publish.json` = `{"draft":false,"id":468135786}`；`SHA256SUMS` 1,405 B、`READY` 65 B |
| finalize | `result.json` state **`PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`**，`pointer_last=true`，`release_id=468135786`，`source_sha=79f84087…`，一次 draft + 一次 finalize，无 Refusal/重试 |
| 公共指针 | `https://console.saisi.online/installers/release-canary.json` → 200，**605 B**，`version=2.0.36`，`channel=canary`；指针字节 sha256 **`d68cfeda90971d21ca7fc3a7ba54fce91fe1bc1857e8307b02b432dc2c3afcc4`**（由 2.0.35 的 `d04847ae…` 晋升）；device exe sha256 `e3d44c0ad018cd4810cd0ca090baa89f9b2f7cdd93113020da698e7256d0b9e1`，`issuedAtMs=1796320637937` |
| 16 个叶子 | `https://console.saisi.online/installers/releases/v2.0.36/canary/` 下 **16/16 HEAD 200 且 Content-Length 与声明一致**；device/console/setup 三个 exe 全量 GET 的 sha256 与 pin 一致，device exe 与指针 `sha256` 一致；`public-asset-source.json` 记录 16/16（11 web + 5 api，字节全部 sha pin） |
| 设备 | DESKTOP-9VH92BJ、DESKTOP-84T3LIN 均为 **2.0.36/canary**、`online=true`、`host.update.current.version=2.0.36`、`pending=null`、`last_swap=null`；DESKTOP-CPH4KB2 仍离线在 2.0.0，未触碰 |
| console | 9VH92BJ console **2.0.36**：`/health` `status=ok devices=3 online=2 version=2.0.36`，页面 meta `console-version=2.0.36`；`/installer` 报 `2.0.36`，已暂存 `SummriseSetup-2.0.36-canary.exe`（93,461,974 B，sha `4fb529fb…846a2`） |

## 2. 失败尝试（保留事实，不改写历史）

- Plan A 曾把 tag `v2.0.36` 指向冻结的绿色祖先 `5a26fced`；installer run `47159152980`
  在 step 20 因 `main.sha=936e9d01 != tag.sha=5a26fced` 失败，未上传 release assets。
- 四个面板提交被前向 revert 后 main tip 变为 `79f84087`；tag 重新指向该 SHA，CI
  `47162853829` 与 installer `47165359158` 均成功，draft `468135786` 随后发布。
- 早期失败 tag v2.0.27 / v2.0.28 / v2.0.29 继续保留，未重写。

## 3. 本次实际交付内容

`79f84087^{tree}` 与 `5a26fced^{tree}` 相同（`a1504279…`）：2.0.36 交付的是 revert 前的
绿色祖先内容——面板视觉重设计、AA 对比度、状态栏重设计、浏览器门禁/移动端滚动与
console 规范 CSS 前缀等修复，以及两项 main CI 修复。**S5 扁平侧栏/四视图/浅色终端
面板不在 2.0.36 内**。

## 4. S5 面板延期到 2.0.37

- `936e9d01` 的浏览器验收失败：本地复现与 CI 都是 **33/66 cases、27/37 interactions**
  失败（既有旧 IA 预设漂移，也有真实小字号/裁剪缺陷）。
- `321dba2c` / `4aeb77b4` / `5d1e68e0` / `936e9d01` 被前向 revert 于
  `435f2856` / `8b194e52` / `0339ea64` / `79f84087`；修复分支 `fix/browser-acceptance-final-panel`
  的 tip `495df8a1`（66/66 cases、36/37 interactions，唯一例外是宿主 CDP 限制）**未合入
  main**。证据包 `evidence-pack-2.0.36-v7` 明确标注 PARTIAL/CONDITIONAL：不得声称最终面板
  随 2.0.36 出货。re-land 方案见 `reland-plan-panel-2.0.37.md`，目标版本 2.0.37。

## 5. 升级与核对

- 设备照旧通过官方 HTTPS 指针自动升级；console 2.0.36 已部署，页面资源内嵌在二进制中，
  无需单独发布页面。无需新的安装开关或配置项。
- 证据实测值：`git rev-parse 'v2.0.36^{}'` = `79f84087…`；指针文件 605 B / sha256
  `d68cfeda…afcc4`；`postrelease-2.0.36.leaves.log` = `LEAVES_RESULT 16 / 16`。

## 6. 证据

路径相对 `.superpowers/sdd/round36-release/`：`ci-tag-installer-planB-2.0.36.md`
（CI/tag/installer/draft）、`installer-2.0.36-watch.md`（Plan A 失败）、
`release-window-planA-2.0.36.md`（发布窗口）、`evidence-2.0.36/release-final-hl1wim6a/`
下的 `result.json`、`publish.json`、`pointer-promote.json`、`public-asset-source.json`、
`native/` 与 `public/`，以及 `postrelease-2.0.36.{pointer.json,leaves.log,health.json,
installer.json,fleet.json,page.html}`；面板延期见 `repro-browser-acceptance-936e9d01.md`、
`review-browser-acceptance-final-panel.md`、`reland-plan-panel-2.0.37.md`、
`evidence-pack-2.0.36-v7.md`。
