/**
 * A small, self-contained QR Code encoder (byte mode) and SVG renderer for the access page.
 *
 * The invite QR must work inside the single-file page bundle with no new runtime dependency and no
 * network. This module implements ISO/IEC 18004 byte-mode encoding for versions 1-40 at error
 * correction levels L/M/Q/H: it picks the smallest version whose data capacity fits the UTF-8
 * payload, adds Reed-Solomon error correction, places the codewords, chooses the mask with the
 * lowest standard penalty and writes the format/version information. Typical invite payloads (a
 * `summrise://invite?...` URI, a few hundred bytes) land around version 10-15 at level M.
 *
 * The matrix is plain data (`modules[row][col]`, true = dark); `qrMatrixToSvg` turns it into a
 * standalone `<svg>` with a four-module quiet zone. Neither function touches the DOM, timers or
 * storage, so the encoder is deterministic and testable without a browser.
 */

export type QrErrorCorrection = "L" | "M" | "Q" | "H";

export type QrMatrix = {
  /** Modules per side: 17 + 4 * version. */
  size: number;
  /** QR version, 1-40. */
  version: number;
  errorCorrection: QrErrorCorrection;
  /** Mask pattern 0-7 that was applied. */
  mask: number;
  /** `modules[row][col]`; true is a dark module. Includes function patterns, not the quiet zone. */
  modules: boolean[][];
};

export type EncodeQrOptions = {
  /** Error correction level; default "M" (recovers ~15% damage and fits invite payloads). */
  errorCorrection?: QrErrorCorrection;
  /** Smallest version to consider; default 1. */
  minVersion?: number;
  /** Largest version to consider; default 40. */
  maxVersion?: number;
  /** Force one mask pattern 0-7; default chooses the lowest-penalty mask. */
  mask?: number;
};

export type QrSvgOptions = {
  /** Quiet zone in modules; default 4 (the ISO minimum). */
  margin?: number;
  /** Pixels per module for the width/height attributes; default 4. */
  moduleSize?: number;
  /** Module colour; default ink `#121214`. */
  dark?: string;
  /** Background colour; default white. */
  light?: string;
  /** Accessible name (also emitted as `<title>` when no separate title is given). */
  label?: string;
  /** Optional `<title>` text; defaults to `label`. */
  title?: string;
  /** Optional class attribute for the root `<svg>`. */
  className?: string;
};

const MIN_VERSION = 1;
const MAX_VERSION = 40;
/** ISO format information uses these 2-bit values for the four error correction levels. */
const ECC_FORMAT_BITS: Record<QrErrorCorrection, number> = { L: 1, M: 0, Q: 3, H: 2 };

/**
 * Error correction codewords per block, indexed by `[errorCorrection][version]` (index 0 unused).
 * Standard ISO/IEC 18004 table.
 */
const ECC_CODEWORDS_PER_BLOCK: Record<QrErrorCorrection, readonly number[]> = {
  L: [
    -1, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30,
    30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30
  ],
  M: [
    -1, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28,
    28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28
  ],
  Q: [
    -1, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30,
    30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30
  ],
  H: [
    -1, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30,
    30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30
  ]
};

/** Error correction blocks per version, indexed by `[errorCorrection][version]` (index 0 unused). */
const NUM_ERROR_CORRECTION_BLOCKS: Record<QrErrorCorrection, readonly number[]> = {
  L: [
    -1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17,
    18, 19, 19, 20, 21, 22, 24, 25
  ],
  M: [
    -1, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31,
    33, 35, 37, 38, 40, 43, 45, 47, 49
  ],
  Q: [
    -1, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40, 43,
    45, 48, 51, 53, 56, 59, 62, 65, 68
  ],
  H: [
    -1, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51,
    54, 57, 60, 63, 66, 70, 74, 77, 81
  ]
};

function isErrorCorrection(value: string): value is QrErrorCorrection {
  return value === "L" || value === "M" || value === "Q" || value === "H";
}

function clampInt(value: number, min: number, max: number, fallback: number): number {
  if (!Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, Math.round(value)));
}

/** Bits available for data + error correction after the function patterns are reserved. */
function rawDataModules(version: number): number {
  let result = (16 * version + 128) * version + 64;
  if (version >= 2) {
    const numAlign = Math.floor(version / 7) + 2;
    result -= (25 * numAlign - 10) * numAlign - 55;
    if (version >= 7) result -= 36;
  }
  return result;
}

/** Total codewords (data + error correction), without the remainder bits. */
function rawCodewords(version: number): number {
  return Math.floor(rawDataModules(version) / 8);
}

/** Data codewords available to the payload at one version and error correction level. */
function dataCodewords(version: number, errorCorrection: QrErrorCorrection): number {
  return (
    rawCodewords(version) -
    ECC_CODEWORDS_PER_BLOCK[errorCorrection][version] * NUM_ERROR_CORRECTION_BLOCKS[errorCorrection][version]
  );
}

/** Character count indicator width in byte mode: 8 bits for versions 1-9, 16 bits for 10-40. */
function byteCountBits(version: number): number {
  return version <= 9 ? 8 : 16;
}

/**
 * Largest byte-mode payload (UTF-8 bytes) that fits one version and error correction level.
 * Returns 0 for a version/level pair that cannot hold even the mode and count header.
 */
export function qrByteCapacity(version: number, errorCorrection: QrErrorCorrection = "M"): number {
  if (!Number.isInteger(version) || version < MIN_VERSION || version > MAX_VERSION) return 0;
  if (!isErrorCorrection(errorCorrection)) return 0;
  const bits = dataCodewords(version, errorCorrection) * 8 - 4 - byteCountBits(version);
  return bits > 0 ? Math.floor(bits / 8) : 0;
}

// ── Bit buffer and Reed-Solomon over GF(256) with the QR primitive polynomial 0x11D ────────────

function appendBits(bits: number[], value: number, length: number): void {
  for (let i = length - 1; i >= 0; i--) bits.push((value >>> i) & 1);
}

function bitsToBytes(bits: number[]): number[] {
  const bytes: number[] = [];
  for (let i = 0; i < bits.length; i += 8) {
    let byte = 0;
    for (let j = 0; j < 8; j++) byte = (byte << 1) | (bits[i + j] ?? 0);
    bytes.push(byte);
  }
  return bytes;
}

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
{
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];
}

function gfMultiply(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

/** Generator polynomial `(x - 1)(x - α)...(x - α^(degree-1))`, highest degree first, without the leading 1. */
function rsDivisor(degree: number): number[] {
  const result: number[] = new Array<number>(degree).fill(0);
  result[degree - 1] = 1;
  let root = 1;
  for (let i = 0; i < degree; i++) {
    for (let j = 0; j < result.length; j++) {
      result[j] = gfMultiply(result[j], root);
      if (j + 1 < result.length) result[j] ^= result[j + 1];
    }
    root = gfMultiply(root, 0x02);
  }
  return result;
}

/** Remainder of `data` divided by the generator polynomial; the error correction codewords. */
function rsRemainder(data: readonly number[], divisor: readonly number[]): number[] {
  const result: number[] = divisor.map(() => 0);
  for (const byte of data) {
    const factor = byte ^ result[0];
    result.shift();
    result.push(0);
    for (let i = 0; i < divisor.length; i++) result[i] ^= gfMultiply(divisor[i], factor);
  }
  return result;
}

// ── Payload encoding ──────────────────────────────────────────────────────────────────────────

/** Byte-mode bit stream, padded to the data capacity (terminator, byte alignment, 0xEC/0x11). */
function encodePayload(data: readonly number[], version: number, errorCorrection: QrErrorCorrection): number[] {
  const capacityBits = dataCodewords(version, errorCorrection) * 8;
  const bits: number[] = [];
  appendBits(bits, 0b0100, 4); // byte mode
  appendBits(bits, data.length, byteCountBits(version));
  for (const byte of data) appendBits(bits, byte, 8);
  appendBits(bits, 0, Math.min(4, capacityBits - bits.length));
  appendBits(bits, 0, (8 - (bits.length % 8)) % 8);
  for (let pad = 0xec; bits.length < capacityBits; pad ^= 0xec ^ 0x11) appendBits(bits, pad, 8);
  return bitsToBytes(bits);
}

/** Split into blocks, add error correction and interleave data then ECC codewords. */
function addErrorCorrectionAndInterleave(
  data: readonly number[],
  version: number,
  errorCorrection: QrErrorCorrection
): number[] {
  const numBlocks = NUM_ERROR_CORRECTION_BLOCKS[errorCorrection][version];
  const blockEccLen = ECC_CODEWORDS_PER_BLOCK[errorCorrection][version];
  const totalCodewords = rawCodewords(version);
  const numShortBlocks = numBlocks - (totalCodewords % numBlocks);
  const shortBlockLen = Math.floor(totalCodewords / numBlocks);
  const divisor = rsDivisor(blockEccLen);

  const blocks: { data: number[]; ecc: number[] }[] = [];
  let offset = 0;
  for (let block = 0; block < numBlocks; block++) {
    const dataLen = shortBlockLen - blockEccLen + (block < numShortBlocks ? 0 : 1);
    const blockData = data.slice(offset, offset + dataLen);
    offset += dataLen;
    blocks.push({ data: blockData, ecc: rsRemainder(blockData, divisor) });
  }

  const result: number[] = [];
  const maxDataLen = shortBlockLen - blockEccLen + (numShortBlocks === numBlocks ? 0 : 1);
  for (let i = 0; i < maxDataLen; i++) {
    for (const block of blocks) {
      if (i < block.data.length) result.push(block.data[i]);
    }
  }
  for (let i = 0; i < blockEccLen; i++) {
    for (const block of blocks) result.push(block.ecc[i]);
  }
  return result;
}

// ── Matrix construction ───────────────────────────────────────────────────────────────────────

/** Alignment pattern centre coordinates for a version (empty for version 1). */
function alignmentPatternPositions(version: number): number[] {
  if (version === 1) return [];
  const numAlign = Math.floor(version / 7) + 2;
  const step = version === 32 ? 26 : Math.ceil((version * 4 + 4) / (numAlign * 2 - 2)) * 2;
  const result: number[] = [6];
  for (let pos = version * 4 + 10; result.length < numAlign; pos -= step) result.splice(1, 0, pos);
  return result;
}

class QrBuilder {
  readonly size: number;
  modules: boolean[][];
  isFunction: boolean[][];

  constructor(version: number) {
    this.size = version * 4 + 17;
    this.modules = Array.from({ length: this.size }, () => new Array<boolean>(this.size).fill(false));
    this.isFunction = Array.from({ length: this.size }, () => new Array<boolean>(this.size).fill(false));
  }

  setFunction(x: number, y: number, dark: boolean): void {
    this.modules[y][x] = dark;
    this.isFunction[y][x] = true;
  }

  drawFinderPattern(cx: number, cy: number): void {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const x = cx + dx;
        const y = cy + dy;
        if (x < 0 || x >= this.size || y < 0 || y >= this.size) continue;
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        this.setFunction(x, y, dist !== 2 && dist !== 4);
      }
    }
  }

  drawAlignmentPattern(cx: number, cy: number): void {
    for (let dy = -2; dy <= 2; dy++) {
      for (let dx = -2; dx <= 2; dx++) {
        this.setFunction(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
      }
    }
  }

  /** Format information: BCH(15, 5) with the 0x5412 XOR mask, written to both copies + dark module. */
  drawFormatBits(errorCorrection: QrErrorCorrection, mask: number): void {
    const data = (ECC_FORMAT_BITS[errorCorrection] << 3) | mask;
    let rem = data;
    for (let i = 0; i < 10; i++) rem = (rem << 1) ^ ((rem >>> 9) * 0x537);
    const bits = ((data << 10) | rem) ^ 0x5412;
    const bit = (i: number): boolean => ((bits >>> i) & 1) !== 0;
    const size = this.size;
    for (let i = 0; i <= 5; i++) this.setFunction(8, i, bit(i));
    this.setFunction(8, 7, bit(6));
    this.setFunction(8, 8, bit(7));
    this.setFunction(7, 8, bit(8));
    for (let i = 9; i < 15; i++) this.setFunction(14 - i, 8, bit(i));
    for (let i = 0; i < 8; i++) this.setFunction(size - 1 - i, 8, bit(i));
    for (let i = 8; i < 15; i++) this.setFunction(8, size - 15 + i, bit(i));
    this.setFunction(8, size - 8, true);
  }

  /** Version information: BCH(18, 6) with generator 0x1F25, for versions 7 and up. */
  drawVersion(version: number): void {
    if (version < 7) return;
    let rem = version;
    for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25);
    const bits = (version << 12) | rem;
    for (let i = 0; i < 18; i++) {
      const dark = ((bits >>> i) & 1) !== 0;
      const a = this.size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      this.setFunction(a, b, dark);
      this.setFunction(b, a, dark);
    }
  }

  drawFunctionPatterns(version: number, errorCorrection: QrErrorCorrection): void {
    const size = this.size;
    for (let i = 0; i < size; i++) {
      this.setFunction(6, i, i % 2 === 0);
      this.setFunction(i, 6, i % 2 === 0);
    }
    this.drawFinderPattern(3, 3);
    this.drawFinderPattern(size - 4, 3);
    this.drawFinderPattern(3, size - 4);

    const align = alignmentPatternPositions(version);
    const numAlign = align.length;
    for (let i = 0; i < numAlign; i++) {
      for (let j = 0; j < numAlign; j++) {
        const overlapsFinder =
          (i === 0 && j === 0) || (i === 0 && j === numAlign - 1) || (i === numAlign - 1 && j === 0);
        if (!overlapsFinder) this.drawAlignmentPattern(align[i], align[j]);
      }
    }
    // Reserve the format areas and the dark module; the real mask bits are written per candidate.
    this.drawFormatBits(errorCorrection, 0);
    this.drawVersion(version);
  }

  /** Place the interleaved codewords in the two-module zigzag, skipping function modules. */
  drawCodewords(codewords: readonly number[]): void {
    const size = this.size;
    let bitIndex = 0;
    const totalBits = codewords.length * 8;
    for (let right = size - 1; right >= 1; right -= 2) {
      if (right === 6) right = 5;
      for (let vert = 0; vert < size; vert++) {
        for (let j = 0; j < 2; j++) {
          const x = right - j;
          const upward = ((right + 1) & 2) === 0;
          const y = upward ? size - 1 - vert : vert;
          if (!this.isFunction[y][x] && bitIndex < totalBits) {
            this.modules[y][x] = ((codewords[bitIndex >>> 3] >>> (7 - (bitIndex & 7))) & 1) !== 0;
            bitIndex++;
          }
        }
      }
    }
  }
}

/** Mask condition for pattern 0-7, evaluated at column x, row y. */
function maskBit(mask: number, x: number, y: number): boolean {
  switch (mask) {
    case 0:
      return (x + y) % 2 === 0;
    case 1:
      return y % 2 === 0;
    case 2:
      return x % 3 === 0;
    case 3:
      return (x + y) % 3 === 0;
    case 4:
      return (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0;
    case 5:
      return ((x * y) % 2) + ((x * y) % 3) === 0;
    case 6:
      return (((x * y) % 2) + ((x * y) % 3)) % 2 === 0;
    default:
      return (((x + y) % 2) + ((x * y) % 3)) % 2 === 0;
  }
}

function applyMask(builder: QrBuilder, mask: number): void {
  const { modules, isFunction, size } = builder;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (!isFunction[y][x] && maskBit(mask, x, y)) modules[y][x] = !modules[y][x];
    }
  }
}

const FINDER_LIKE_A = 0b00001011101;
const FINDER_LIKE_B = 0b10111010000;

function finderLikeCount(seq: boolean[], size: number): number {
  let count = 0;
  for (let start = 0; start + 11 <= size; start++) {
    let bits = 0;
    for (let k = 0; k < 11; k++) bits = (bits << 1) | (seq[start + k] ? 1 : 0);
    if (bits === FINDER_LIKE_A || bits === FINDER_LIKE_B) count++;
  }
  return count;
}

/** Standard four-rule mask penalty (N1=3, N2=3, N3=40, N4=10); lower is better. */
function penaltyScore(modules: boolean[][], size: number): number {
  let penalty = 0;

  // N1: runs of five or more same-coloured modules in a row or column.
  for (let i = 0; i < size; i++) {
    let rowColor = false;
    let rowRun = 0;
    let colColor = false;
    let colRun = 0;
    for (let j = 0; j < size; j++) {
      if (modules[i][j] === rowColor) {
        rowRun++;
      } else {
        rowColor = modules[i][j];
        rowRun = 1;
      }
      if (rowRun === 5) penalty += 3;
      else if (rowRun > 5) penalty += 1;

      if (modules[j][i] === colColor) {
        colRun++;
      } else {
        colColor = modules[j][i];
        colRun = 1;
      }
      if (colRun === 5) penalty += 3;
      else if (colRun > 5) penalty += 1;
    }
  }

  // N2: 2x2 blocks of one colour.
  for (let y = 0; y < size - 1; y++) {
    for (let x = 0; x < size - 1; x++) {
      const color = modules[y][x];
      if (color === modules[y][x + 1] && color === modules[y + 1][x] && color === modules[y + 1][x + 1]) penalty += 3;
    }
  }

  // N3: finder-like 1:1:3:1:1 pattern with four light modules on either side.
  for (let i = 0; i < size; i++) {
    const row: boolean[] = new Array<boolean>(size);
    const col: boolean[] = new Array<boolean>(size);
    for (let j = 0; j < size; j++) {
      row[j] = modules[i][j];
      col[j] = modules[j][i];
    }
    penalty += (finderLikeCount(row, size) + finderLikeCount(col, size)) * 40;
  }

  // N4: dark/light balance, 10 points per 5% away from an even split.
  let dark = 0;
  for (const row of modules) for (const module of row) if (module) dark++;
  const total = size * size;
  penalty += Math.floor(Math.abs((dark * 100) / total - 50) / 5) * 10;

  return penalty;
}

/** Build the matrix for one fixed version, error correction level and mask. */
function buildMatrix(
  version: number,
  errorCorrection: QrErrorCorrection,
  payload: readonly number[],
  forcedMask: number | null
): QrMatrix {
  const builder = new QrBuilder(version);
  builder.drawFunctionPatterns(version, errorCorrection);
  const codewords = addErrorCorrectionAndInterleave(
    encodePayload(payload, version, errorCorrection),
    version,
    errorCorrection
  );
  builder.drawCodewords(codewords);

  let bestMask = forcedMask;
  let bestPenalty = Number.POSITIVE_INFINITY;
  const candidates = forcedMask === null ? [0, 1, 2, 3, 4, 5, 6, 7] : [forcedMask];
  for (const mask of candidates) {
    const candidate = new QrBuilder(version);
    candidate.modules = builder.modules.map((row) => row.slice());
    candidate.isFunction = builder.isFunction;
    applyMask(candidate, mask);
    candidate.drawFormatBits(errorCorrection, mask);
    const score = penaltyScore(candidate.modules, candidate.size);
    if (bestMask === null || score < bestPenalty) {
      bestMask = mask;
      bestPenalty = score;
    }
  }
  const chosen = bestMask ?? 0;
  const finalBuilder = new QrBuilder(version);
  finalBuilder.modules = builder.modules.map((row) => row.slice());
  finalBuilder.isFunction = builder.isFunction;
  applyMask(finalBuilder, chosen);
  finalBuilder.drawFormatBits(errorCorrection, chosen);
  return {
    size: finalBuilder.size,
    version,
    errorCorrection,
    mask: chosen,
    modules: finalBuilder.modules
  };
}

/**
 * Encode `text` as a QR Code (byte mode, UTF-8). Chooses the smallest version from `minVersion` to
 * `maxVersion` whose capacity fits, then the lowest-penalty mask unless `mask` is given.
 *
 * Throws `RangeError` when the payload does not fit `maxVersion` at that error correction level.
 */
export function encodeQr(text: string, options: EncodeQrOptions = {}): QrMatrix {
  const errorCorrection = options.errorCorrection ?? "M";
  if (!isErrorCorrection(errorCorrection)) throw new RangeError(`unknown QR error correction level: ${String(errorCorrection)}`);
  const minVersion = clampInt(options.minVersion ?? MIN_VERSION, MIN_VERSION, MAX_VERSION, MIN_VERSION);
  const maxVersion = clampInt(options.maxVersion ?? MAX_VERSION, MIN_VERSION, MAX_VERSION, MAX_VERSION);
  if (minVersion > maxVersion) throw new RangeError(`QR version range is empty: ${minVersion}..${maxVersion}`);
  if (options.mask !== undefined && (!Number.isInteger(options.mask) || options.mask < 0 || options.mask > 7)) {
    throw new RangeError(`QR mask must be an integer 0-7, got ${String(options.mask)}`);
  }
  const payload = Array.from(new TextEncoder().encode(text));
  for (let version = minVersion; version <= maxVersion; version++) {
    const capacityBits = dataCodewords(version, errorCorrection) * 8;
    // The character count indicator widens from 8 to 16 bits at version 10.
    if (4 + byteCountBits(version) + payload.length * 8 <= capacityBits) {
      return buildMatrix(version, errorCorrection, payload, options.mask ?? null);
    }
  }
  throw new RangeError(
    `payload of ${payload.length} bytes does not fit QR version ${maxVersion} at error correction ${errorCorrection}`
  );
}

// ── SVG rendering ─────────────────────────────────────────────────────────────────────────────

function escapeXml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}

/**
 * Render a QR matrix as one standalone `<svg>` string: a light background rectangle, one dark path
 * and a quiet zone. The output contains no scripts, links or external resources, so it is safe to
 * mount in the page. The default 4-module margin is the ISO quiet zone.
 */
export function qrMatrixToSvg(matrix: QrMatrix, options: QrSvgOptions = {}): string {
  const margin = clampInt(options.margin ?? 4, 0, 32, 4);
  const moduleSize = clampInt(options.moduleSize ?? 4, 1, 64, 4);
  const dark = options.dark ?? "#121214";
  const light = options.light ?? "#ffffff";
  const total = matrix.size + margin * 2;
  const pixels = total * moduleSize;
  const label = options.label ?? "";
  const title = options.title === undefined ? label : options.title;

  let path = "";
  for (let y = 0; y < matrix.size; y++) {
    for (let x = 0; x < matrix.size; x++) {
      if (matrix.modules[y][x]) path += `M${x + margin} ${y + margin}h1v1h-1z`;
    }
  }

  const attrs: string[] = [
    'xmlns="http://www.w3.org/2000/svg"',
    `viewBox="0 0 ${total} ${total}"`,
    `width="${pixels}"`,
    `height="${pixels}"`,
    'shape-rendering="crispEdges"'
  ];
  if (label !== "" || title !== "") {
    attrs.push('role="img"');
    if (label !== "") attrs.push(`aria-label="${escapeXml(label)}"`);
  } else {
    attrs.push('aria-hidden="true"');
  }
  if (options.className !== undefined && options.className !== "") attrs.push(`class="${escapeXml(options.className)}"`);

  const titleEl = title !== "" ? `<title>${escapeXml(title)}</title>` : "";
  return (
    `<svg ${attrs.join(" ")}>${titleEl}` +
    `<rect width="${total}" height="${total}" fill="${escapeXml(light)}"/>` +
    `<path d="${path}" fill="${escapeXml(dark)}"/></svg>`
  );
}

/** Convenience: encode `text` and render it as an SVG string. */
export function encodeQrSvg(text: string, options: EncodeQrOptions & QrSvgOptions = {}): string {
  const { margin, moduleSize, dark, light, label, title, className, ...encodeOptions } = options;
  const matrix = encodeQr(text, encodeOptions);
  return qrMatrixToSvg(matrix, { margin, moduleSize, dark, light, label, title, className });
}
