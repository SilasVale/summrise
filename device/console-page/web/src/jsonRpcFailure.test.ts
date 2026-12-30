import { describe, expect, it } from "vitest";
import { jsonRpcFailureSentence } from "./jsonRpcFailure";
import { ToolError } from "./terminal";

const en = (_zh: string, text: string) => text;
const zh = (text: string, _en: string) => text;

describe("jsonRpcFailureSentence", () => {
  it.each([
    [-32602, "argument", /arguments did not fit \(-32602\)/i, /different versions/i],
    [-32001, "authorization", /not authorized for it \(-32001\)/i, /permissions/i],
    [-32002, "destructive", /destructive call \(-32002\)/i, /nothing ran/i],
    [-32603, "internal", /internal error \(-32603\)/i, /try again shortly/i],
    [-32600, "format", /request format \(-32600\)/i, /refresh/i],
    [-32601, "method", /tool or method \(-32601\)/i, /update the machine/i]
  ])("maps %i with its meaning and next step", (code, raw, meaning, next) => {
    const sentence = jsonRpcFailureSentence(new ToolError(raw, 200, code, true), en);
    expect(sentence).not.toBeNull();
    expect(sentence!).toMatch(meaning);
    expect(sentence!).toMatch(next);
    expect(sentence!).toContain(`Machine's answer: ${raw}`);
  });

  it("uses the page's language for the code and keeps the machine's raw answer", () => {
    const sentence = jsonRpcFailureSentence(
      new ToolError("未知字段 offset", 200, -32602, true),
      zh
    );
    expect(sentence).toContain("参数不符合要求（-32602）");
    expect(sentence).toContain("页面与机器版本不一致");
    expect(sentence).toContain("机器原始应答：未知字段 offset");
  });

  it("leaves unknown codes, missing codes and non-ToolErrors to their callers", () => {
    expect(jsonRpcFailureSentence(new ToolError("busy", 200, -32003, true), en)).toBeNull();
    expect(jsonRpcFailureSentence(new ToolError("refused", 200, null, true), en)).toBeNull();
    expect(jsonRpcFailureSentence(new Error("plain"), en)).toBeNull();
    expect(jsonRpcFailureSentence(null, en)).toBeNull();
  });
});
