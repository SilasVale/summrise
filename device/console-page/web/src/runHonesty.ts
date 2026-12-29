/**
 * The one place the console says what a run answer does *not* prove.
 *
 * These sentences are the client-facing half of the pre-hosted-rollout obligation: an accepted run
 * is boot-scoped and not exit-durable, an unknown answer is never a success or a failure, a replay
 * names the original run and has no exit code, and only `runs.get` holds a finished record. Every
 * string is fixed — no command, argument, run id, host path, token or output body is ever inserted —
 * so no caller can turn a recovery hint into a second output channel or a blind-retry instruction.
 */
import type { RunState } from "./runFormat";
import { runLimitDetailDecision, runLimitationDecision } from "./logic";

export const RUN_LIMITATIONS = {
  accepted:
    "The device accepted this run in memory for this boot only; the answer is not exit-durable, " +
    "and the result is not recorded until you observe a terminal status or a history row.",
  unknown:
    "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit " +
    "code has been verified. Do not run it again to find out; check the run id instead.",
  replayed:
    "A replay names the original run but carries no exit code; it is not a new result and adds " +
    "no exit fact.",
  finalRecord:
    "A finished record lives in runs.get on this run id; until you see that row, nothing here " +
    "is a durable result."
} as const;

/**
 * The limitation a state still carries, or "" once an observed result needs no caveat.
 *
 * `accepted` and `unknown` are unconfirmed; `no_such_run` has no device row, so the only honest
 * pointer is to the durable record. A `running` answer already says what it is and adds no claim,
 * while `succeeded`/`failed` carry an observed exit and therefore no limitation.
 */
export function runLimitation(s: RunState, tr?: (zh: string, en: string) => string): string {
  return localizeLimitation(runLimitationDecision(s), tr);
}

/**
 * The same limitations, at full length, from the one contract in `device/run-limits/v1.json`.
 *
 * `RUN_LIMITATIONS` above is the short sentence the state chip already carries. These seven are the
 * resolved literals for the files at this base (dedupe=durable512, exit=supervisor,
 * worker=typedRefusal), written as single contiguous lines so the parity gate can compare them
 * byte-for-byte with the Rust declaration. No caller inserts a command, id, path, token, output or
 * exit into them: a caveat is fixed copy, never a second output channel or a retry instruction.
 */
export const RUN_LIMIT_DETAILS = {
  accepted:
    "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row.",
  unknown:
    "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead.",
  replayed:
    "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact.",
  finalRecord:
    "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result.",
  dedupe:
    "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects.",
  exit:
    "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone.",
  worker:
    "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker."
} as const;

/** Chinese copy for the fixed limitation sentences; the English strings stay the source truth. */
const RUN_LIMIT_ZH: Record<string, string> = {
  [RUN_LIMIT_DETAILS.accepted]:
    "机器只在本次启动的内存中接受了这次运行；应答不会持久保留退出状态，在观察到终止状态或历史记录之前，结果不会被记录。",
  [RUN_LIMIT_DETAILS.unknown]:
    "结果未确认：它既不算成功，也不算失败，更不是退出码 0，且没有验证过任何退出码。不要为了确认而重新运行；请检查运行 ID。",
  [RUN_LIMIT_DETAILS.replayed]:
    "重放只指明原始运行，不携带退出码；它不是新的结果，也不会增加退出事实。",
  [RUN_LIMIT_DETAILS.finalRecord]:
    "已完成的记录保存在该运行 ID 的 runs.get 中；在看到那条记录之前，这里的内容都不是持久结果。",
  [RUN_LIMIT_DETAILS.dedupe]:
    "去重依赖设备上一个有界的 512 行摘要账本：最旧的行被淘汰后，重试仍可能启动第二个进程并产生副作用。",
  [RUN_LIMIT_DETAILS.exit]:
    "设备正常停止时会在有界期限内排空工作进程，并把未结束的运行关闭为“已中断”且不带退出码；强制退出或超时仍可能只留下中断记录，绝不会是观测到的成功，且已完成的写入不会被撤销。",
  [RUN_LIMIT_DETAILS.worker]:
    "如果无法创建工作线程，设备会停止子进程并拒绝该调用；没有所属工作线程时不会返回已接受的应答。"
};

type Tr = (zh: string, en: string) => string;

/** Translate a fixed English limitation sentence (or a space-joined detail list) to Chinese. */
function localizeLimitation(en: string, tr?: Tr): string {
  if (!tr || en === "") return en;
  for (const [sentence, chinese] of Object.entries(RUN_LIMIT_ZH)) {
    if (en === sentence) return tr(chinese, en);
  }
  let zh = en;
  for (const [sentence, chinese] of Object.entries(RUN_LIMIT_ZH)) {
    zh = zh.split(sentence).join(chinese);
  }
  return tr(zh, en);
}

/**
 * The whole fixed caveat a non-terminal state still carries, in one stable order.
 *
 * Observed results (`succeeded`/`failed`) prove their exit and carry no caveat. Every other state
 * gets the same three variant sentences, so a rebase cannot leave one surface less honest than
 * another; `unknown` alone adds the replay sentence, and only the state's own mapping chooses its
 * first sentence. Pure: no clock, network, DOM or interpolation.
 */
export function runLimitDetail(s: RunState, tr?: Tr): string {
  return localizeLimitation(runLimitDetailDecision(s), tr);
}
