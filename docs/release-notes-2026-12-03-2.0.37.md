# 2.0.37 发布记录（2026-12-03，最终事实）

本文件记录 2.0.37 的最终发布事实，每项均为本会话实测或证据确认；未执行、未合入的事不写。实际发布源是
`origin/main` = `c74be770d22b9108d898979a2e69bfea3fcebeca`（annotated tag `v2.0.37`，tag object
`4857053855e934c923f42e1bfb32f974d0a6702e` → `c74be770`）；本地 `main` ref 仍停在 `936e9d01`，
那不是发布源。

## 1. 发布事实（实测）

| 项目 | 最终值 |
|---|---|
| tag / source | `main` `c74be770d22b9108d898979a2e69bfea3fcebeca`；annotated `v2.0.37` tag object `4857053855e934c923f42e1bfb32f974d0a6702e`，peeled `c74be770` |
| CI | ci run [`47209676021`](https://github.com/SilasVale/summrise/actions/runs/47209676021) success |
| installer | installer run [`47212310329`](https://github.com/SilasVale/summrise/actions/runs/47212310329) success |
| draft / 发布 | release `468422098`，**16 assets / 16 leaves** |
| finalize | `.superpowers/sdd/round36-release/evidence-2.0.37/release-final-ggfdxyty` 的 state **`PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`**，`pointer_last=true` |
| 公共指针 | `2.0.37`，**605 B**，sha256 **`bf37d515fbb9aff80860852f3b2bedd3eaebf55123620b563bf8ab558aa63533`**；device exe sha256 `7889a5e99f3a3db7cf486fbaae7c2031c891b8dfcb6b46a3b3e557a9d99eb958` |
| 设备 | DESKTOP-9VH92BJ pid `22576`、DESKTOP-84T3LIN pid `16680` 均运行 **2.0.37**（current 2.0.37、previous 2.0.36，update 已应用，trigger=`start`） |
| console | **2.0.37** live sha `1d63046c95111328a9100fad6ce9008a4e7473114750713828972719442659d3` / 8,620,032 B；页面 meta `2.0.37`，无 2.0.36 残留；`/installer` 已暂存 `SummriseSetup-2.0.37-canary.exe` sha `518818ee080c09179efab8fd40afd79e97e60e3e9e19400c61677e243c2171c3` / 93,484,808 B，备份 `.bak-2.0.36` 存在 |

## 2. 本次实际交付内容

- **S5 扁平面板**：Overview / Work / Live / Machine 四视图与浅色终端；浏览器验收 **66/66 cases、36/37 interactions**，唯一例外是一个经证实的宿主 CDP 限制，不是产品缺陷。
- **console**：S5 + SegmentedTabs + 无障碍（a11y）改动。
- **landing v2**：真实脱敏 hero / activity 与中文 i18n。
- **平台原生窗口标题栏**（安全评审 APPROVE）。
- **a11y gate 扩展**。

## 3. 发布期间发现并修复的五个真实回归

1. **browser acceptance 语义**：验收断言与扁平最终面板不匹配，修正后 66/66 cases、36/37 interactions。
2. **landing 390 overflow**：390 px 视口的横向溢出修复。
3. **console S5 gate 对齐**：S5 浏览器门禁与最终结构对齐。
4. **console spacing tokens**：间距 token 统一，并通过收尾门禁。
5. **Electron `src/*.js` twins**：`src/*.js` 与 `src/*.ts` 双份载荷不一致，重建 2.0.37 Electron payload 后一致。

这五项都在发布窗口内修复并合入 `c74be770`，不是遗留待办。

## 4. tag 迁移（一次性，未发布）

tag `v2.0.37` 曾一次性从 `e8cfdcf5` 移到 `c74be770`：前者对应的 installer 因 payload 失败，且当时没有
draft，因此这次移动发生在发布之前。发布完成后指针与 draft 均指向 `c74be770`，没有再次改 tag。

## 5. 升级与核对

- 设备照旧通过官方 HTTPS 指针自动升级；两台机器均从 2.0.36 应用到 2.0.37（trigger=`start`），
  previous 保留为 2.0.36。
- console 2.0.37 已部署，页面资源内嵌在二进制中，无 2.0.36 残留，无需单独发布页面；`/installer`
  的 2.0.37 安装包与备份可供回滚。
- 无需新的安装开关或配置项。

## 6. 证据

路径相对 `.superpowers/sdd/round36-release/`：`release-record-2.0.37.md`、`evidence-2.0.37/release-final-ggfdxyty`
（state `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`、`pointer_last=true`），以及本文件第 1 节列出的 CI /
installer run、draft id、指针与 sha256 实测值。与 RELEASE.md 的关系见
[Releasing, and proving it landed](RELEASE.md) 的 “Release 2.0.37” 一节。
