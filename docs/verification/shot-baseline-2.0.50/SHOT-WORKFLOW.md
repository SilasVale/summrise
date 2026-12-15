# 截图基线与比图工作流（SHOT-WORKFLOW）

> 2.0.50 基线（`718fe1a2`）的权威截图画廊 + 后续重构分支如何与它比图。
> 这是所有页面重构「有没有动到不该动的页面」的判据。
>
> 基线目录：`/mnt/build/page-redesign/shots/baseline-2.0.50/`
> 基线清单：`/mnt/build/page-redesign/shots/baseline-2.0.50/MANIFEST.json`
> 比图工具：`/mnt/build/page-redesign/shots/diff-png.mjs`
> 记录分支：`verify/shot-baseline`（worktree `/mnt/build/wt-gallery`）

---

## 0. 一句话

在分支的 worktree 里用**确定性脚本** `screenshot.mjs`（commit `0c5a8a4f`）以 `SHOT_NOW=2026-12-14T15:00:07Z`
截一套图，再用 `diff-png.mjs` 与 `baseline-2.0.50` 逐像素比；`review` 为 0 才算没动到别人的页面，
每一条 `review`/新增/缺失都必须登记在 `reviewed-changes.json` 台账里。

---

## 1. 基线是什么

| 项 | 值 |
|---|---|
| 版本 | 2.0.50（tag `v2.0.50`） |
| commit | `718fe1a26227c55f938f761e5b2396508f93bcc8`（`718fe1a2`） |
| `SHOT_NOW` | `2026-12-14T15:00:07Z`（= tag commit 时间，epoch `1797260407`；`TZ=UTC`） |
| 截图脚本 | `device/console-page/web/scripts/screenshot.mjs`，取自 `0c5a8a4f`（`test/screenshot-determinism`），sha256 `10032979…060a` |
| Node | `v22.23.1` |
| Chromium | Chrome for Testing `149.0.7827.55`（`ms-playwright/chromium-1228`） |
| Playwright | `1.61.1`（`playwright-core`，来自 `npm ci`） |
| 内容 | **246 张 PNG + `index.html` gallery**，PNG 合计 17,131,819 B，含 gallery 共 17,172,827 B（约 16.4 MiB） |
| 覆盖 | 8 个 pass：1280/800/390/360 × light/dark；每个 pass 覆盖 Home、Machines、Overview、Tools、Memory、Activity、Access、Terminal、Screen、Browser、Files、Runs、Machine 等页面状态 |

`MANIFEST.json` 记录 commit、`SHOT_NOW`、工具版本、张数、总大小和**每个文件的 sha256**。
校验基线没被动过：

```bash
node -e '
const { createHash } = require("node:crypto");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const dir = "/mnt/build/page-redesign/shots/baseline-2.0.50";
const m = JSON.parse(readFileSync(path.join(dir, "MANIFEST.json"), "utf8"));
let bad = 0;
for (const [name, sha] of Object.entries(m.sha256)) {
  const got = createHash("sha256").update(readFileSync(path.join(dir, name))).digest("hex");
  if (got !== sha) { console.log("MISMATCH", name); bad += 1; }
}
console.log(bad === 0 ? `ok: ${Object.keys(m.sha256).length} files match` : `${bad} mismatched`);
'
```

**基线目录只读**：不要覆盖、不要往里补图。新版本 = 新目录（如 `baseline-2.0.51/`）+ 新 MANIFEST。

---

## 2. 在任意分支生成截图

### 2.1 自己的 worktree

不要在主工作树跑；每个 lane 一个 worktree：

```bash
cd /home/zss/summrise-product
git worktree add /mnt/build/wt-<lane> <your-branch>
cd /mnt/build/wt-<lane>
```

### 2.2 环境（每次 shell 都要设）

```bash
export PATH="$HOME/.nvm/versions/node/v22.23.1/bin:$PATH"
export TZ=UTC
export CONSOLE_BROWSER="$HOME/.cache/ms-playwright/chromium-1228/chrome-linux64/chrome"
export CONSOLE_SHOT_ROOT=/mnt/build/page-redesign/shots
export SHOT_NOW=2026-12-14T15:00:07Z   # 必须等于 MANIFEST.json 的 shotNow
```

`SHOT_NOW` 是页面时钟与所有 fixture 时间戳的基准：**换一个值，大量含时间的图都会变**，
比图就全是 review。唯一例外：确实要建新基线时才用新值，并写进新 MANIFEST。

`CONSOLE_SHOT_ROOT` 只是输出根目录；tag 不能含 `/`、不能逃出根目录。
`CONSOLE_BROWSER` 指向已安装的 Chromium；不设则用 Playwright 自带的（版本要一致）。

### 2.3 确定性脚本

2.0.50 树里的 `screenshot.mjs` 是旧版（非确定性）。用 `0c5a8a4f` 的版本，**只在 worktree 里，不提交**：

```bash
git checkout 0c5a8a4f -- device/console-page/web/scripts/screenshot.mjs
# 跑完/提交前还原：
git restore --source=HEAD --staged --worktree device/console-page/web/scripts/screenshot.mjs
```

（脚本按自身位置找 `../dist/index.html`，所以必须放在原路径，不能拷到别处。）

### 2.4 依赖与构建

```bash
cd device/console-page/web
npm ci

# 分支改了页面源码时必须重新构建——截图截的是 dist/index.html：
npm run build
```

不要拿陈旧的 `dist/index.html` 当分支结果。只想验证 2.0.50 本身时可以不 build。

### 2.5 截图

```bash
node scripts/screenshot.mjs <tag>       # 输出到 $CONSOLE_SHOT_ROOT/<tag>/
```

耗时约 5–8 分钟（机器空闲时实测 308–317 s；本轮机器有负载时更慢）。判定成功的标志是**最后一行 `screenshot: ok` 且 exit 0**，
不是「看起来截完了」。失败/异常要看日志里的：

- `page error` / `capture failure` / `uncaptured`：有页面没截到，tag 不能用；
- `failed API`：fixture 与页面请求不匹配，结果不可信；
- `console error(s) (not fatal)`：已知 fixture 噪声（见 §7），不阻断，但要确认数量与基线一致。

### 2.6 完整命令（复制即用）

```bash
export PATH="$HOME/.nvm/versions/node/v22.23.1/bin:$PATH"
export TZ=UTC
export CONSOLE_BROWSER="$HOME/.cache/ms-playwright/chromium-1228/chrome-linux64/chrome"
export CONSOLE_SHOT_ROOT=/mnt/build/page-redesign/shots
export SHOT_NOW=2026-12-14T15:00:07Z

cd /mnt/build/wt-<lane>
git checkout 0c5a8a4f -- device/console-page/web/scripts/screenshot.mjs
cd device/console-page/web
npm ci && npm run build
node scripts/screenshot.mjs <tag> 2>&1 | tee /mnt/build/page-redesign/shots/<tag>.log
cd /mnt/build/wt-<lane>
git restore --source=HEAD --staged --worktree device/console-page/web/scripts/screenshot.mjs
```

---

## 3. 与基线比图

`diff-png.mjs` 零依赖（只用 `node:zlib`），PC 上直接跑：

```bash
node /mnt/build/page-redesign/shots/diff-png.mjs \
  /mnt/build/page-redesign/shots/baseline-2.0.50 \
  /mnt/build/page-redesign/shots/<tag> \
  --out /mnt/build/page-redesign/shots/<tag>-diff \
  --tol 8 --noise-pct 0.001
```

参数：

| 参数 | 默认 | 含义 |
|---|---|---|
| `--out <dir>` | `<candidate>-diff` | 报告与热力图输出目录 |
| `--tol <n>` | `8` | 单通道差值超过 n 才算一个像素变了（8 忽略文字抗锯齿的 ±1..3） |
| `--noise-pct <p>` | `0.05` | 变化像素占比 ≤ p% 且尺寸未变 → `noise`；否则 `review`。**本工作流建议用 `0.001`**（理由见 §5） |
| `--no-images` | 关 | 不写热力图 PNG |

输出（`--out` 下）：

- `report.md`：汇总 + 所有非 identical 文件的表（状态、文件、变化像素数、百分比、bbox、最大 Δ、tile）；
- `report.json`：机器可读的 `summary` 与 `results`；
- `<page>.diff.png`：每个 `review` 文件的热力图（红=变化像素，灰=原图淡化）。

`index.html`、`MANIFEST.json` 等非 PNG 文件被忽略；只比 PNG。

**退出码**：`review > 0` 时 exit 1，否则 0。CI/脚本里以此为准。

---

## 4. 怎么判定

看 `report.md` 顶部的汇总：`246 files -> N identical, M noise, R review`。

| 状态 | 含义 | 判定 |
|---|---|---|
| `identical` | 0 个像素变化 | 通过 |
| `noise` | 变化占比在噪声带内、尺寸不变 | 通过，但必须满足 §5 的单文件条件 |
| `review` | 超出噪声带 | **不通过**：逐个看热力图，登记或修复 |
| `review`（`only in baseline`，即 missing） | 基线有、候选没有 | 页面被删/改名/截图崩溃 → 要么是预期的删除并登记，要么是 regression |
| `review`（`only in candidate`，即 extra） | 基线没有、候选多了 | 新页面（登记）或重复/意外产物（排查） |
| `review`（尺寸变化，`dimensions` 形如 `1280x900 -> 1280x901`） | 布局高度/宽度变了 | 页面被移动/溢出 → 查 |
| `review`（bbox 很大 / tile 很多） | 真改动 | 查 |

判定规则（重要）：

1. **missing / extra / 尺寸变化一律当 review**，哪怕像素差很小——这是「页面被移动」的信号。
2. 只有 §5 形状的 `noise` 可以放过。
3. 每一条 review 必须能在 `reviewed-changes.json`（§6）里找到对应条目，否则该分支不能算通过。
4. 有疑问就打开 `--out` 里的 `.diff.png`，红色区域就是变化的像素。

---

## 5. 噪声地板

同一台机器、同一 `SHOT_NOW`、同一工具链跑两次（`baseline-2.0.50-a` vs `-b`，即现在的
`baseline-2.0.50` vs `baseline-2.0.50-b`）的结果：

```
246 files -> 242 identical, 4 noise, 0 review
```

4 个噪声文件（每个都只有 **1 个像素**变化）：

| 文件 | 变化像素 | 占比 | 最大 Δ | bbox |
|---|---|---|---|---|
| `connect-endpoint-800.png` | 1 | 0.000139% | 9 | 108,553 1×1 |
| `connect-tokens-800.png` | 1 | 0.000139% | 9 | 108,553 1×1 |
| `home-offline-800.png` | 1 | 0.000139% | 15 | 108,558 1×1 |
| `machine-dark.png` | 1 | 0.000087% | 19 | 447,335 1×1 |

- **最大变化百分比：0.000139%**（report.md 显示为四舍五入的 `0.0001%`；最小图 360×844 上 1 px ≈ 0.000329%）。
- **最大通道差 Δ：19**。
- 噪声文件集合**不是固定的**：`test/screenshot-determinism` lane 在 `SHOT_NOW=…15:00:00Z` 下只看到 2 个
  （`activity-sticky-1280/390` 已稳定）。所以**按形状判，不按文件名判**：1 px、Δ 小、尺寸不变 = 噪声。

**建议阈值**：

- 比图统一 `--noise-pct 0.001`（默认 0.05 太宽，约 576 px@1280 的真改动会被吞成 noise）。
- 在该阈值下，任何 `noise` 文件还必须满足 `changedPixels === 1 && maxDelta <= 32`；不满足就当 review。
- 任何尺寸变化、missing、extra 无条件 review。

---

## 6. 登记「预期改动」（reviewed-changes 台账）

分支上放 `reviewed-changes.json`（建议放分支根或任务目录），格式：

```json
{
  "baseline": "2.0.50",
  "branch": "refactor/home-first-screen",
  "commit": "<被审查的 commit sha>",
  "reviewedBy": "<agent / 人>",
  "date": "2026-12-15",
  "entries": [
    {
      "file": "home.png",
      "status": "changed",
      "reason": "Home 首屏改为先给舰队摘要，标题下移",
      "evidence": "docs/superpowers/plans/... 或 任务 id"
    },
    {
      "file": "machines-390-dark.png",
      "status": "added",
      "reason": "Machines 页新增 390 宽度的 dark 状态截图",
      "evidence": "task: page-redesign/machines"
    },
    {
      "file": "browser.png",
      "status": "removed",
      "reason": "Browser destination 合并进 Device 的 tab，不再单独截图",
      "evidence": "docs/PRODUCT.md 五 surface 决策"
    }
  ]
}
```

规则：

- `file` 用基线/报告里的**精确文件名**（含 `-dark`、宽度后缀）。
- `status` 只能是 `changed` | `added` | `removed`（`added` 对应 extra，`removed` 对应 missing）。
- 每条必须有 `reason` 和 `evidence`；没有证据的条目视为未登记。
- 只登记**有意的**改动；发现不想要的改动 → 修代码，不是登记。
- 台账不能替代 report：两者一起附在任务/PR 里。

逐条检查「所有非 identical 都已登记」：

```bash
node -e '
const fs = require("node:fs");
const report = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
const ledger = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const registered = new Set(ledger.entries.map((e) => e.file));
const open = report.results.filter((r) => r.status !== "identical" && !registered.has(r.name));
const stale = [...registered].filter((f) => !report.results.some((r) => r.name === f && r.status !== "identical"));
console.log(`${report.summary.review} review / ${report.summary.noise} noise; unregistered: ${open.length}`);
for (const r of open) console.log("  UNREGISTERED", r.status, r.name);
for (const f of stale) console.log("  STALE ENTRY (no longer differs)", f);
process.exitCode = open.length === 0 ? 0 : 1;
' /mnt/build/page-redesign/shots/<tag>-diff/report.json ./reviewed-changes.json
```

---

## 7. 已知 fixture 噪声与限制（2.0.50 基线）

两次基线运行一致、非致命、不阻断（`screenshot: 28 console error(s) (not fatal)`，两次都是 28 条）：

- 每个 pass 在 `boot` 阶段 2 条 `404`（静态资源/fixture 未覆盖）；
- 每个 pass 的 `home` 1 条 `500`（Home 某个请求 fixture 未覆盖）；
- `activity-1000` 在 1280-light / 390-light 各 2 条 `404`。

这些是脚本 fixture 的缺口，不是页面 bug，也不影响确定性（两次运行相同）。
`page error`、`failed API`、`uncaptured` 均为 **0**；两次运行都 exit 0 且 `screenshot: ok`。

限制：

- `index.html` gallery 不参与像素比较；
- 脚本只覆盖它列出的页面状态（`screenshot: page states:` 一段），不是全站；
- 需要 device grant 的页面按 device-picker 状态截，不 fake 终端/MCP 应答；
- 比图对字体渲染敏感：必须用同一 Chromium 版本（`chromium-1228`）与同一 `SHOT_NOW`。

---

## 8. 本次产物与复现记录

| 产物 | 路径 |
|---|---|
| 权威基线 | `/mnt/build/page-redesign/shots/baseline-2.0.50/`（246 PNG + index.html + MANIFEST.json） |
| 第二次运行（自比用） | `/mnt/build/page-redesign/shots/baseline-2.0.50-b/` |
| 运行日志 | `/mnt/build/page-redesign/shots/baseline-2.0.50-a.log`、`baseline-2.0.50-b.log` |
| 自比报告 | `/mnt/build/page-redesign/shots/selfdiff-2.0.50/report.md`、`report.json` |
| 记录分支 | `verify/shot-baseline`（worktree `/mnt/build/wt-gallery`） |

复现：

```bash
# 两次运行（同一环境变量，见 §2.2）：
node scripts/screenshot.mjs baseline-2.0.50-a
node scripts/screenshot.mjs baseline-2.0.50-b
# 自比：
node /mnt/build/page-redesign/shots/diff-png.mjs \
  /mnt/build/page-redesign/shots/baseline-2.0.50-a \
  /mnt/build/page-redesign/shots/baseline-2.0.50-b \
  --out /mnt/build/page-redesign/shots/selfdiff-2.0.50
# 结果：246 files -> 242 identical, 4 noise, 0 review
```

（自比跑完后 `baseline-2.0.50-a` 被重命名为 `baseline-2.0.50`；报告里的路径是重命名前的名字。）
