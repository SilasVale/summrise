import { describe, expect, it } from "vitest";
import { encodeQr, encodeQrSvg, qrByteCapacity, qrMatrixToSvg } from "./qr";

describe("the self-contained QR encoder", () => {
  it("encodes a short payload as a version-1 matrix with the three finder patterns", () => {
    const matrix = encodeQr("HELLO");
    expect(matrix.version).toBe(1);
    expect(matrix.size).toBe(21);
    expect(matrix.modules).toHaveLength(21);
    expect(matrix.modules.every((row) => row.length === 21)).toBe(true);
    // Finder pattern corners (7x7 dark border, 1-module light ring, 3x3 dark centre).
    for (const [ox, oy] of [
      [0, 0],
      [14, 0],
      [0, 14]
    ] as const) {
      const at = (x: number, y: number) => matrix.modules[oy + y]![ox + x]!;
      expect(at(0, 0)).toBe(true);
      expect(at(6, 0)).toBe(true);
      expect(at(0, 6)).toBe(true);
      expect(at(1, 1)).toBe(false);
      expect(at(2, 2)).toBe(true);
      expect(at(4, 4)).toBe(true);
      expect(at(5, 5)).toBe(false);
    }
    // Timing pattern alternates along row/column 6 between the finders.
    for (let i = 8; i <= 12; i++) expect(matrix.modules[6]![i]).toBe(i % 2 === 0);
  });

  it("is deterministic and chooses the smallest fitting version at each error correction level", () => {
    const text = "summrise://invite?code=smr-inv-4K7Q-9M2X&endpoint=http%3A%2F%2F127.0.0.1%3A18080%2Fmcp%2Fall&token=abc123&name=Li";
    for (const level of ["L", "M", "Q", "H"] as const) {
      const first = encodeQr(text, { errorCorrection: level });
      const second = encodeQr(text, { errorCorrection: level });
      expect(second.version, level).toBe(first.version);
      expect(second.mask, level).toBe(first.mask);
      expect(second.modules, level).toEqual(first.modules);
      expect(first.size).toBe(17 + 4 * first.version);
    }
    // A higher correction level never needs a smaller version than a lower one.
    const l = encodeQr(text, { errorCorrection: "L" }).version;
    const h = encodeQr(text, { errorCorrection: "H" }).version;
    expect(h).toBeGreaterThanOrEqual(l);
    // A long payload grows past version 1 and prints a stable matrix.
    const long = encodeQr("x".repeat(300));
    expect(long.version).toBeGreaterThan(1);
    expect(long.size).toBe(17 + 4 * long.version);
    expect(encodeQr("x".repeat(300)).modules).toEqual(long.modules);
  });

  it("handles UTF-8 payloads and rejects impossible payloads", () => {
    const zh = encodeQr("接入对象：李工的 DSH");
    expect(zh.size).toBeGreaterThanOrEqual(21);
    expect(zh.modules.some((row) => row.some(Boolean))).toBe(true);
    expect(() => encodeQr("x".repeat(10_000))).toThrow(RangeError);
    expect(() => encodeQr("x", { errorCorrection: "Z" as never })).toThrow(RangeError);
    expect(() => encodeQr("x", { mask: 9 })).toThrow(RangeError);
    expect(qrByteCapacity(1, "M")).toBe(14);
    expect(qrByteCapacity(2, "M")).toBeGreaterThan(qrByteCapacity(1, "M"));
  });

  it("renders a safe, deterministic standalone SVG with a quiet zone and accessible label", () => {
    const matrix = encodeQr("summrise://invite?code=smr-inv-AAAA-BBBB&endpoint=http%3A%2F%2F127.0.0.1%3A18080%2Fmcp%2Fall&token=t&name=Li");
    const svg = qrMatrixToSvg(matrix, { moduleSize: 4, margin: 3, label: "接入二维码" });
    expect(svg).toBe(qrMatrixToSvg(matrix, { moduleSize: 4, margin: 3, label: "接入二维码" }));
    expect(svg.startsWith("<svg ")).toBe(true);
    expect(svg).toContain('role="img"');
    expect(svg).toContain('aria-label="接入二维码"');
    expect(svg).toContain(`viewBox="0 0 ${matrix.size + 6} ${matrix.size + 6}"`);
    expect(svg).toContain(`width="${(matrix.size + 6) * 4}"`);
    expect(svg).toContain("<title>接入二维码</title>");
    expect(svg).toContain("<path d=\"M");
    expect(svg).toContain('fill="#121214"');
    expect(svg).not.toContain("<script");
    expect(svg).not.toContain("<foreignObject");
    // A payload-derived name with XML metacharacters is escaped, never injected.
    const evil = encodeQrSvg("x", { label: '"><script>alert(1)</script>' });
    expect(evil).not.toContain("<script>alert(1)</script>");
    expect(evil).toContain("&quot;&gt;&lt;script&gt;");
    expect(encodeQrSvg("same")).toBe(encodeQrSvg("same"));
  });
});
