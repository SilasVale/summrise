# 发布验收脚本：可重复的只读 HTTP+git 检查（task-679 / R10-428）

Owner `release-verifier-builder`（task-679，claim expected_revision=1 → rev2；owner 已落）。Repo `/home/zss/summrise-product`，分支 `docs/goal-loop-recovery`。As-of 2026-12-05T09:07Z。

**边界与诚实口径：** 唯一代码写入是 `scripts/verify-release.py`；本文件与下面两个产物是本证据目录内的证据。未 tag、未 push、未升级、未触发 CI、未改指针/lock/设备/console、未改 products。**2.0.43 尚未发布**（`release-2.0.43-plan-v2.md §0`：main tip `d82620c5` attempt-1 CI FAIL），本脚本只是发布后的验收准备；下文自测一律针对**当前已发布的 2.0.42**，不代表 2.0.43 存在或 good。

## 1. 交付物

| 文件 | 作用 |
|---|---|
| `scripts/verify-release.py` | 验收脚本（Python 3，可执行权限）；HTTP + git，不依赖 MCP |
| `verify-release-2.0.42-selftest.log` | 自测 stdout（PASS/FAIL 表，41/0） |
| `verify-release-2.0.42-evidence.json` | 证据 JSON：35 条 URL 记录（status/bytes/sha256/expected/ok）+ 41 条 check + verdict |

选择 `.py` 而非 `.sh`：SHA256SUMS/inventory/health 的 JSON 解析、逐 URL 证据 JSON、幂等覆盖写和 curl 子进程管理用 Python 更短更可测（任务书允许）。

## 2. 输入契约

```
python3 scripts/verify-release.py --version 2.0.43 \
    --manifest <manifest.json> \
    --pointer-previous 4b25fdc609e527226f3641b4947f4edd504172b3a064ae5bab4e40f933c6660a \
    --out verify-release-2.0.43-evidence.json
```

- `--version`（默认 `2.0.43`）、`--tag`（默认 `v<version>`）、expected sha（`--source-sha` 期望剥皮 commit、`--pointer-sha` 期望指针 raw sha）、`--pointer-bytes`（默认 605）、16 资产名/字节/哈希 —— 后四项由 `--manifest` 提供。
- manifest 形状：`{version, tag, channel, source_sha, pointer_sha256, pointer_bytes, device_asset, assets:[{name,bytes,sha256} ×16]}`。资产数 ≠16 立即退出（fail-closed）。
- 可选覆盖：`--base-url`（默认 `https://console.saisi.online/installers/releases/<tag>/<channel>`）、`--pointer-url`、`--console-url`、`--git-remote`（默认 `origin`）、`--channel`、`--retries`（默认 3）、`--timeout`（默认 120 s）。
- **2.0.43 的 manifest 不得预填猜测值**：`source_sha`/16 资产 sha+size/指针 raw sha 必须在 tag 与 finalize 完成后 live-read 再填；脚本对非 2.0.42 且无 `--manifest` 直接拒绝，避免声称 2.0.43 已发布。`--pointer-previous` 对 2.0.43 应传**最后一刻重新 GET** 的 2.0.42 指针 raw sha（当前值 `4b25fdc6…`），检查当前指针 raw sha 与之不同（指针确实推进）。

## 3. 检查项（对应 plan v2 验收矩阵）

| 组 | 检查 |
|---|---|
| A 公共指针 | GET `https://console.saisi.online/installers/release-canary.json`：status 200、605 B、raw sha256、JSON 可解析、`version`、`channel=canary`、`sha256`==device 资产 sha、`artifactUrl`==`base/<device_asset>`；若给 `--pointer-previous`，当前 raw sha 必须≠它 |
| B 16 leaves | 每资产先 HEAD（200 + `Content-Length`==期望字节），再 GET（200 + 实际字节 + sha256==期望）；逐资产一行。另交叉验 `inventory.json` 的 version/sourceSha/mirror、`SHA256SUMS` 的 14 行 name→sha 全等、`READY` body==`sha256(SHA256SUMS raw bytes)` |
| C git | `git ls-remote <remote> refs/tags/<tag> refs/tags/<tag>^{}`：两者均 40-hex；tag object sha≠peeled（annotated）；peeled==`source_sha`；本地 `git cat-file -t <tag_sha>`==`tag`、`git cat-file -t <peeled>`==`commit` |
| D console | `https://console.saisi.online/health`：200 + JSON `version`；console 页 200 + `<meta name="console-version" content="<version>">` |

**只读/幂等/有界/非零退出：** 只发 GET/HEAD 与 `git ls-remote`/`git cat-file`；不 fetch、不 tag、不 push、不改 config、不动指针/lock/设备。下载进 `TemporaryDirectory`，退出即删。curl 强制 `-4 --http1.1 --retry N --retry-all-errors --retry-delay 1 --connect-timeout 10 --max-time<timeout>`；git 调用设 `GIT_TERMINAL_PROMPT=0` 且单次 30 s 超时 + 有界重试。重复运行覆盖同一 `--out`，verdict/checks 不变。任一 FAIL → 打印表后 `exit 1`。

## 4. 自测（针对当前 2.0.42，通过）

```bash
cd /home/zss/summrise-product/.superpowers/sdd/round36-release
python3 ../../../scripts/verify-release.py --version 2.0.42 \
  --pointer-previous 3cc8539f39852b69f3269ba97fc580f436776afa33417f3fb7b650bba08dd146 \
  --out verify-release-2.0.42-evidence.json
```

命令：见 `verify-release-2.0.42-selftest.log`；生成时间 2026-12-05T09:07:32Z；**TOTAL 41 PASS / 0 FAIL，VERDICT=PASS，SCRIPT_RC=0**。

关键实测值（全部 PASS）：
- 指针 605 B、raw sha `4b25fdc609e527226f3641b4947f4edd504172b3a064ae5bab4e40f933c6660a`，`version=2.0.42`、`sha256=c6bef671…`、`artifactUrl=.../v2.0.42/canary/summrise-device-2.0.42-canary.exe`；`pointer.advanced` PASS（当前≠2.0.41 的 `3cc8539f…`）。
- 16 leaves HEAD+GET 全 200、字节与 sha 全匹配（含 setup 187,174,165 B、console 9,005,056 B/445c8bea…、device 26,105,344 B/c6bef671…、SHA256SUMS 1,405 B/5503af0a…、READY 65 B/b0066a48…）；`SHA256SUMS.entries` 14 行全等；`READY`==sha256(SHA256SUMS)。
- git：tag object `619ceb11964f370cbd9372188e676a33684937a2`、peeled `be3b2697ae81b0bf76f68648e8304fdd1d430153`（==inventory.sourceSha），`cat-file -t` 分别 `tag`/`commit`。
- console：`/health` version `2.0.42`；页面 meta `console-version=2.0.42`。
- 证据 JSON：35 条 URL 记录（1 指针 + 16×2 HEAD/GET + health + page），每条含 `status`/`bytes`/`sha256`/期望值/`ok`；HEAD 的 `bytes` 取 Content-Length，GET 的 `sha256` 为实算值。

**幂等性复核：** 相邻两次同参运行（08:56Z 与 08:58Z）的 `checks` 数组与 `summary`/`verdict` 完全相同；差异仅两处且均非断言项：`out` 文件名、health URL 的 `sha256`（`uptime_s` 每次自增）。**非零退出复核：** 一次中途运行遇到 `git ls-remote` 瞬时超时 → 4 条 C-git check FAIL、`VERDICT=FAIL`、脚本 rc=1（随后给 git 调用加了 `GIT_TERMINAL_PROMPT=0` + 30 s 有界超时，最终自测全绿）。

## 5. 设备侧三断言：本脚本覆盖不到，必须人工 runbook

脚本只覆盖公网 HTTP + git + console 页面。**设备侧 pack 三断言无法只读远程证明**（需要真机 stop 服务、移动 pack、读本地 `state.json`/`events.jsonl`），按 `release-2.0.43-plan-v2.md §3` 人工执行，脚本不尝试、也不得据此宣称验收通过：

1. **84T 升级前**：逐项复核 §3.1 基线；先原子移走 `browser\current` → `.pack-pre-2.0.43`（已存在即 STOP）；触发浏览断言 ApiError `code=="browser_pack_missing"`（只认 code 字面量，**禁止 `Select-String` 子串计数**）；恰好一次 `sc.exe stop SummriseLaunch`，永不 start。
2. **三断言（缺一即 FAIL）**：(i) `current.txt=2.0.43`、`previous.txt=2.0.42`、`state.json.install.version=2.0.43`、service running 且 `startedAt` 晚于 `2026-12-05T00:37:01Z`；(ii) `chrome-headless-shell.exe` 存在、224,965,632 B、sha `b61a280f…be665`；(iii) **本轮新落库** `browser_pack.delivery` 事件（version=2.0.43、`ts_ms>=startedAt_ms`、`outcome∈{present,installed}`、`exe_sha256` 匹配、`reason_kind=none`、此后无 missing 行）；事件 detached spawn 可滞后至 10 min，等不到即 FAIL。
3. **9VH**：不做 pack move、不需错误码确认；一次 stop；`current/previous=2.0.43/2.0.42`、pack sha/size 不变、交付事件同 (iii)；console 先建 `.bak-2.0.42` 验 sha `445c8bea…`/9,005,056 B 再一次 swap，loopback `/health` 期望 2.0.43、无 RESIDUAL。
4. **FAIL 回退**：保留证据与 `.pack-pre-2.0.43`，`Copy-Item` 恢复 pack；不回滚版本、不 start、不二次 stop、不改 tag/指针；2.0.43 不宣布 good。

## 6. 结论

脚本已就绪并通过当前 2.0.42 的 41 项只读自测；**对 2.0.43 未运行、未声称发布**。发布后填入 live-read manifest、传 `pointer_previous=4b25fdc6…`，脚本全绿 + 设备侧三断言人工全绿，才构成 `release-2.0.43-plan-v2.md` 的验收矩阵闭环。
