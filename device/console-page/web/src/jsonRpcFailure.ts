/**
 * What the page says for a JSON-RPC error the machine answered with.
 *
 * `callTool` classifies a valid JSON-RPC `error` object answered over HTTP below 500 as the
 * machine's own answer, not a transport failure; these sentences give the operator the protocol
 * code's meaning and next step. The machine's own message is kept in the sentence so the cause is
 * visible without hovering. Unknown codes return `null`: callers keep their own sentence.
 */
import { ToolError } from "./terminal";

export type FailureText = (zh: string, en: string) => string;

export function jsonRpcFailureSentence(cause: unknown, tr: FailureText): string | null {
  if (!(cause instanceof ToolError) || cause.code === null) return null;
  const raw = cause.message.trim();
  const answer = raw === "" ? "" : tr(`机器原始应答：${raw}`, `Machine's answer: ${raw}`);
  const join = (zh: string, en: string) =>
    tr(answer === "" ? zh : `${zh}${answer}`, answer === "" ? en : `${en} ${answer}`);
  switch (cause.code) {
    case -32602:
      return join(
        "机器认为这次请求的参数不符合要求（-32602）。请刷新页面后重试；如果仍然失败，可能是页面与机器版本不一致，请更新后再试。",
        "The machine refused the request because its arguments did not fit (-32602). Refresh the page and try again; if it still fails, the page and the machine may be different versions."
      );
    case -32001:
      return join(
        "机器拒绝了这次操作：当前连接没有它的授权（-32001）。请检查 AI 接入或群组权限后重试。",
        "The machine denied this call: this connection is not authorized for it (-32001). Check the AI connection or group permissions, then try again."
      );
    case -32002:
      return join(
        "机器不允许这次破坏性调用（-32002），没有执行任何操作。请检查当前连接或授权后重试。",
        "The machine does not allow this destructive call (-32002), so nothing ran. Check this connection or its permissions, then try again."
      );
    case -32603:
      return join(
        "机器内部处理出错（-32603）。请查看机器的原始应答，稍后重试。",
        "The machine hit an internal error (-32603). Read its answer and try again shortly."
      );
    case -32600:
      return join(
        "机器认为这次请求的格式不正确（-32600）。请刷新页面后重试。",
        "The machine rejected the request format (-32600). Refresh the page and try again."
      );
    case -32601:
      return join(
        "机器没有这个工具或方法（-32601）。请刷新页面或更新机器后再试。",
        "The machine does not have this tool or method (-32601). Refresh the page or update the machine, then try again."
      );
    default:
      return null;
  }
}
