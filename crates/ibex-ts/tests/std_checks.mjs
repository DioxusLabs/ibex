// Compares the standard library with simple versions of the same functions, on inputs chosen for each.
// Run by `std_checks.rs`. By hand, in an empty directory: `ibex3c --ibx --init . --node-modules`,
// copy this file there and run it with Node.
//
// If a check fails, assume that the library is wrong. Change an expected result only together with the
// doc comment it comes from, and say so in the commit.
//
// Rules for a check:
//   - Take expected results from the docs, not from the module's code. Inputs may come from both.
//   - Pass only inputs the function accepts. A `requires` that fails is a failure, never a skip.
//   - Keep every input that ever exposed a bug as an example.
//
// @ref LLP 0020.033#3-design — plain Node, with inputs that do not depend on the code under test
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import * as algo from '@ibex/std/algo';
import * as bitset from '@ibex/std/bitset';
import * as codec from '@ibex/std/crypto';
import * as dfa from '@ibex/std/dfa';
import * as hash from '@ibex/std/hash';
import * as json from '@ibex/std/json';
import * as pool from '@ibex/std/pool';
import * as text from '@ibex/std/text';

const RUNS = Number(process.env.STD_CHECK_RUNS ?? 4000);
const I32_MAX = 2147483647, I32_MIN = -2147483648;

// ---------- Inputs ----------

let state = 1;
const random = () => {
  state = (state + 0x6d2b79f5) >>> 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
/** An integer from `lo` to `hi`, both included. */
const int = (lo, hi) => lo + Math.floor(random() * (hi - lo + 1));
const pick = (list) => list[int(0, list.length - 1)];
const many = (n, make) => Array.from({ length: n }, make);
const latin1 = (s) => Uint8Array.from(Buffer.from(s, 'latin1'));
const str = (b, start = 0, end = b.length) => Buffer.from(b.subarray(start, end)).toString('latin1');
/** Random bytes, or now and then one byte repeated: carries and counters fail on full or empty data. */
const anyBytes = (n) => { const same = int(0, 7) ? null : pick([0, 255, 127, 128]); return Uint8Array.from({ length: n }, () => same ?? int(0, 255)); };
/** Up to `n` pieces from a list of strings and byte arrays, joined, with the odd random byte. */
const join = (pieces, n) => Uint8Array.from(many(int(0, n), () => (int(0, 19) ? pick(pieces) : anyBytes(1))).flatMap((p) => [...(typeof p === 'string' ? latin1(p) : p)]));
/** `[bytes, start, end]`, with something else on both sides of the part that counts. Now and then `end` comes too early. */
const inside = (part) => { const before = anyBytes(int(0, 3)), after = pick([anyBytes(int(0, 3)), part.slice(0, 4)]); return [Uint8Array.of(...before, ...part, ...after), before.length, before.length + (int(0, 7) ? part.length : int(0, part.length))]; };
/** A range of `b` that may be invalid. */
const range = (b) => int(0, 5) ? [int(0, b.length), int(0, b.length)].sort((x, y) => x - y) : [pick([-1, 0, 1, b.length + 1, I32_MAX, I32_MIN]), pick([-1, 0, b.length, b.length + 1, I32_MAX])];
/** Output of about the size needed, full of leftovers, and an offset that may be invalid. */
const output = (need) => { const out = anyBytes(Math.max(0, need + int(-2, 4))); return [out, int(0, 3) ? int(0, 3) : pick([-1, out.length, out.length + 1, 1000, I32_MAX, I32_MIN])]; };
const ints = (n, spread) => Int32Array.from({ length: n }, () => (int(0, 9) ? int(-1, spread) : pick([I32_MAX, I32_MIN, 0, I32_MAX - 1])));

// ---------- Running ----------

const results = [];
/** `inputs(size)` makes the arguments. `size` grows from 0 to 40, so the first failure is a small one, and ends with a few large ones. */
function check(name, inputs, body, examples = []) {
  state = 1;
  for (let run = -examples.length; run < RUNS; run++) {
    const args = run < 0 ? examples[run + examples.length] : inputs(run < RUNS * 0.98 ? Math.floor((run * 41) / RUNS) : int(41, 1100));
    const shown = args.map((a) => (ArrayBuffer.isView(a) ? `${a.constructor.name}[${a}]` : JSON.stringify(a))).join(', ');
    try {
      body(...args);
    } catch (e) {
      results.push(`FAIL ${name}(${shown.slice(0, 2000)})\n     ${String(e.message).split('\n').filter(Boolean).slice(0, 12).join('\n     ')}`);
      return;
    }
  }
  results.push(`ok ${name}`);
}
/** Call `fn`, whose output buffer is `out`, and compare the end offset and every byte with `expected`. */
function writes(out, at, expected, fn, partly = false) {
  const fits = expected !== null && at >= 0 && at + expected.length <= out.length;
  const after = out.slice();
  if (fits) after.set(expected, at);
  const got = fn();
  assert.equal(got, fits ? at + expected.length : -1);
  if (fits || !partly) assert.deepEqual(out, after);
}
const validRange = (b, start, end) => start >= 0 && start <= end && end <= b.length;

// ---------- text ----------

const decodeStrict = (b) => { try { return new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(b); } catch { return null; } };
const CODE_POINTS = [0, 0x41, 0x7f, 0x80, 0x7ff, 0x800, 0xd7ff, 0xe000, 0xfeff, 0xfffd, 0xffff, 0x10000, 0x3ffff, 0x40000, 0x10ffff];
const utf8 = CODE_POINTS.map((c) => new TextEncoder().encode(String.fromCodePoint(c)));
const badUtf8 = [[0x80], [0xbf], [0xc0, 0x80], [0xc1, 0xbf], [0xe0, 0x9f, 0xbf], [0xed, 0xa0, 0x80], [0xf0, 0x8f, 0xbf, 0xbf], [0xf4, 0x90, 0x80, 0x80], [0xf5], [0xff]];
/** Good sequences, sequences that are always wrong, cut-off ones, and good ones with one byte changed. */
const utf8Piece = () => { const b = [...pick(utf8)]; switch (int(0, 5)) { case 0: return pick(badUtf8); case 1: return b.slice(0, int(1, b.length)); case 2: b[int(0, b.length - 1)] ^= 1 << int(0, 7); return b; case 3: b[int(0, b.length - 1)] = int(0x70, 0xff); return b; default: return b; } };
const utf8Bytes = (size) => Uint8Array.from(many(int(0, 1 + size / 8), utf8Piece).flat());

check('utf8NextCodePoint', (n) => inside(utf8Bytes(n)), (b, pos, end) => {
  const got = text.utf8NextCodePoint(b, pos, end);
  const length = [1, 2, 3, 4].find((k) => pos + k <= end && decodeStrict(b.subarray(pos, pos + k)) !== null);
  assert.equal(got.ok, length !== undefined);
  if (got.ok) assert.deepEqual([got.cp, got.next], [decodeStrict(b.subarray(pos, pos + length)).codePointAt(0), pos + length]);
});
check('isValidUtf8', (n) => [utf8Bytes(n)], (b) => assert.equal(text.isValidUtf8(b), decodeStrict(b) !== null));

const NUMBERS = ['0', '00', '7', '42', '2147483647', '2147483648', '2147483649', '4294967295', '4294967296', '4294967300', '5000000000', '9999999999', '42949672950', '99999999999999999999'];
const digits = () => (int(0, 2) ? pick(NUMBERS) : many(int(0, 12), () => int(0, 9)).join(''));
const numberText = () => inside(latin1(pick(['', '', '-', '+', '--', ' ']) + digits() + pick(['', '', 'x', '-', ' ', '/', ':', '.5'])));
const parses = (parse, pattern, lo, hi) => (b, start, end) => {
  const got = parse(b, start, end);
  const m = pattern.exec(str(b, start, end));
  const ok = m !== null && Number(m[0]) >= lo && Number(m[0]) <= hi;
  assert.equal(got.ok, ok);
  if (ok) assert.deepEqual([got.value, got.next], [Number(m[0]) + 0, start + m[0].length]);
};
check('parseU32Dec', numberText, parses(text.parseU32Dec, /^[0-9]+/, 0, 4294967295));
check('parseI32Dec', numberText, parses(text.parseI32Dec, /^[+-]?[0-9]+/, I32_MIN, I32_MAX));
check('trimAsciiRange', (n) => inside(join([' ', '\t', '\n', '\r', '\0', '\v', '\f', 'a', '@', '\x1f', '!', '\xa0'], 6 + n / 8)), (b, start, end) => {
  const got = text.trimAsciiRange(b, start, end);
  const all = str(b, start, end), kept = all.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '');
  assert.ok(start <= got.start && got.start <= got.end && got.end <= end);
  assert.equal(str(b, got.start, got.end), kept);
  if (kept) assert.equal(got.start, start + all.length - all.replace(/^[ \t\n\r]+/, '').length);
});

// ---------- json ----------

const K = json.JsonTokenKind;
const JSON_PIECES = ['"', '"', '"', '\\', '\\u', '\\u00e9', '\\uD83D', '\\n', '\\"', '\\/', '\\x', '\x11', '\x19\x11\x12\x13', '0', '1', '9', '12', '-', '+', '.', 'e', 'E', '{', '}', '[', ']', ':', ',', ' ', '\t', '\n', '\r', 'true', 'false', 'null', 'tru', 'nullx', 'a', 'f', 'g', 'G', '@', '`', '/'];
const jsonNumber = () => pick(['', '-']) + pick(['0', '1', '10', '007', '']) + pick(['', '', '.', '.5', '.05']) + pick(['', '', 'e', 'E+', 'e-', 'e5', 'E+07', 'e-1', `e${pick([...'*,./:'])}5`]) + pick(['', '', ',', 'x', '.', 'e']);
const jsonString = () => `"${many(int(0, 4), () => pick(['a', ' ', '\x7f', '\xe9', '\\n', '\\\\', '\\"', '\\u00e9', `\\u${many(4, () => pick(['0', '9', 'a', 'F', 'c', 'D', '\x10', '\x19', 'g', '@', '/', ':', '`', 'G'])).join('')}`, '\x1f', '\n'])).join('')}${pick(['"', '"', '"', ''])}`;
const jsonText = (n) => inside(join([...JSON_PIECES, jsonNumber(), jsonString()], 1 + n / 5));
const none = (kind) => ({ kind });
/** `m[1]` is the text the token's `start..end` covers, `before` bytes into the match. */
const token = (kind, m, pos, before = 0) => { const start = pos + before; return { kind, start, end: start + m[1].length, next: pos + m[0].length }; };
const simpleString = (b, pos, end) => { const m = /^"((?:[^"\\\x00-\x1f]|\\["\\/bfnrt]|\\u[0-9a-fA-F]{4})*)"/.exec(str(b, pos, end)); return m ? token(K.String, m, pos, 1) : none(K.Error); };
// A number that is followed by the start of a fraction or exponent it does not finish is an error.
const simpleNumber = (b, pos, end) => { const s = str(b, pos, end); const m = /^(-?(?:0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?)/.exec(s); const rest = m && s[m[0].length]; return !m || (!m[3] && (/[eE]/.test(rest ?? '') || (!m[2] && rest === '.'))) ? none(K.Error) : token(K.Number, m, pos); };
const simpleKeyword = (b, pos, end) => { const m = /^(true|false|null)/.exec(str(b, pos, end)); return m ? token({ true: K.True, false: K.False, null: K.Null }[m[1]], m, pos) : none(K.Error); };
const simpleSkip = (b, pos, end) => pos + /^[ \t\n\r]*/.exec(str(b, pos, end))[0].length;
const simpleToken = (b, pos0, end) => {
  const pos = simpleSkip(b, pos0, end), c = str(b, pos, Math.min(pos + 1, end));
  if (c === '') return none(K.Eof);
  const mark = '{}[]:,'.indexOf(c);
  if (mark >= 0) return token(K.LBrace + mark, [c, c], pos);
  return (c === '"' ? simpleString : /[-0-9]/.test(c) ? simpleNumber : simpleKeyword)(b, pos, end);
};
/** The docs do not say what `start`, `end` and `next` are for an error or the end of the text. */
const scans = (scan, simple) => (b, pos, end) => { const got = scan(b, pos, end), want = simple(b, pos, end); for (const k in want) assert.equal(got[k], want[k], `${k} is ${got[k]}, expected ${want[k]}`); };
check('jsonSkipWs', jsonText, (b, pos, end) => assert.equal(json.jsonSkipWs(b, pos, end), simpleSkip(b, pos, end)));
check('jsonScanString', () => inside(latin1(int(0, 9) ? jsonString() : str(jsonText(9)[0]))), scans(json.jsonScanString, simpleString));
check('jsonScanNumber', () => inside(latin1(int(0, 9) ? jsonNumber() : str(jsonText(9)[0]))), scans(json.jsonScanNumber, simpleNumber));
check('jsonScanKeyword', jsonText, scans(json.jsonScanKeyword, simpleKeyword));
check('jsonNextToken', jsonText, scans(json.jsonNextToken, simpleToken));

const quoted = (b) => new TextEncoder().encode(JSON.stringify(new TextDecoder('utf-8', { ignoreBOM: true }).decode(b)));
const toQuote = (n) => { const b = Uint8Array.from(many(int(0, 1 + n / 6), () => (int(0, 2) ? utf8Piece() : [pick([0, 8, 9, 10, 11, 12, 13, 31, 32, 34, 47, 92, 127, int(0, 127)])])).flat()); return [b, ...range(b)]; };
check('jsonEscapedByteLen', toQuote, (b, start, end) => assert.equal(json.jsonEscapedByteLen(b, start, end), validRange(b, start, end) ? quoted(b.subarray(start, end)).length : -1));
check('writeJsonString', (n) => { const [b, start, end] = toQuote(n); return [...output(validRange(b, start, end) ? quoted(b.subarray(start, end)).length : 4), b, start, end]; }, (out, pos, b, start, end) => {
  const before = out.slice();
  writes(out, pos, validRange(b, start, end) ? quoted(b.subarray(start, end)) : null, () => {
    const got = json.writeJsonString(out, pos, b, start, end);
    if (!got.ok) { assert.equal(got.next, pos); assert.deepEqual(out, before, 'a failed write must leave `out` alone'); }
    return got.ok ? got.next : -1;
  });
});

// ---------- algo ----------

const list = (n) => ints(int(0, n), pick([2, 5, 60]));
const sortedList = (n) => list(n).sort();
const target = (xs) => (xs.length && int(0, 2) ? pick(xs) + (int(0, 2) - 1) | 0 : pick([I32_MIN, I32_MAX, 0, 1, 3]));
const search = (n) => { const xs = sortedList(n); return [xs, target(xs)]; };
check('binarySearchI32', search, (xs, t) => { const at = algo.binarySearchI32(xs, t); if (xs.includes(t)) assert.equal(xs[at], t); else assert.equal(at, -1); });
check('lowerBoundI32', search, (xs, t) => assert.equal(algo.lowerBoundI32(xs, t), xs.filter((x) => x < t).length));
check('upperBoundI32', search, (xs, t) => assert.equal(algo.upperBoundI32(xs, t), xs.filter((x) => x <= t).length));
check('foldI32Wrap', (n) => [list(n), int(-9, 9)], (xs, init) => assert.equal(algo.foldI32Wrap(xs, init, (a, x) => (Math.imul(a, 31) + x) | 0), xs.reduce((a, x) => (Math.imul(a, 31) + x) | 0, init)));
const doubles = (n) => Float64Array.from({ length: int(0, n) }, () => pick([0, -0, 0.5, 1, -1, 1e300, NaN, Infinity, 0.1]));
check('foldF64', (n) => [doubles(n)], (xs) => assert.equal(algo.foldF64(xs, 1, (a, x) => a / 2 + x), xs.reduce((a, x) => a / 2 + x, 1)));
check('countWhereI32', (n) => [list(n)], (xs) => assert.equal(algo.countWhereI32(xs, (x) => x > 1), xs.filter((x) => x > 1).length));
check('findFirstI32', (n) => [list(n)], (xs) => assert.equal(algo.findFirstI32(xs, (x) => x > 1), xs.findIndex((x) => x > 1)));
const withSpace = (make) => (n) => { const xs = make(n); return [xs, ints(xs.length + int(0, 3), 99)]; };
check('mapIntoI32', withSpace(list), (xs, out) => { const want = out.slice(); want.set(xs.map((x) => (x * 3 + 1) | 0)); algo.mapIntoI32(xs, out, (x) => (Math.imul(x, 3) + 1) | 0); assert.deepEqual(out, want); });
/** The docs do not say what is left in `out` after the results. */
const filters = (filter, simple) => (xs, out) => { const want = simple(xs), n = filter(xs, out); assert.equal(n, want.length); assert.deepEqual([...out.subarray(0, n)], [...want]); };
const where = (test) => (xs) => [...xs.keys()].filter((i) => test(xs[i]));
check('filterIntoI32', withSpace(list), filters((xs, out) => algo.filterIntoI32(xs, out, (x) => x > 1), (xs) => xs.filter((x) => x > 1)));
check('filterIndicesI32', withSpace(list), filters((xs, out) => algo.filterIndicesI32(xs, out, (x) => x > 1), where((x) => x > 1)));
check('filterIndicesU32', withSpace((n) => Uint32Array.from(list(n))), filters((xs, out) => algo.filterIndicesU32(xs, out, (x) => x > 2147483647), where((x) => x > 2147483647)));
check('filterIndicesF64', withSpace(doubles), filters((xs, out) => algo.filterIndicesF64(xs, out, (x) => x >= 0.5), where((x) => x >= 0.5)));
check('insertionSortI32', (n) => [list(n)], (xs) => { const want = xs.slice().sort(); algo.insertionSortI32(xs); assert.deepEqual(xs, want); });
check('dedupSortedI32', (n) => { const xs = sortedList(n); return [xs, int(0, 2) ? xs.length : int(0, xs.length)]; }, (xs, n) => {
  const want = [...new Set(xs.subarray(0, n))], rest = [...xs.subarray(n)];
  assert.equal(algo.dedupSortedI32(xs, n), want.length);
  assert.deepEqual([...xs.subarray(0, want.length), ...xs.subarray(n)], [...want, ...rest]);
});

// ---------- bitset ----------

const word = () => pick([0, 1, 0x80000000, 0xffffffff, 0x55555555, int(0, 0xffffffff)]);
const words = (n) => { const same = int(0, 3) ? null : word(); return Uint32Array.from({ length: int(0, 1 + n / 8) }, () => same ?? word()); };
const bitAt = (n) => { const w = words(n), bits = w.length * 32; return [w, int(0, 7) ? int(0, Math.max(0, bits - 1)) : pick([-1, bits - 1, bits, bits + 1, -32, I32_MAX, I32_MIN])]; };
const has = (w, bit) => bit >= 0 && bit < w.length * 32;
const binary = (w) => w.toString(2).padStart(32, '0').split('').reverse();
const changesBit = (change, digit) => (w, bit) => { const want = w.slice(); if (has(w, bit)) { const d = binary(w[bit >> 5]); d[bit % 32] = digit; want[bit >> 5] = parseInt(d.reverse().join(''), 2); } assert.equal(change(w, bit), has(w, bit)); assert.deepEqual(w, want); };
check('bitsetTestBit', bitAt, (w, bit) => assert.equal(bitset.bitsetTestBit(w, bit), has(w, bit) && binary(w[bit >> 5])[bit % 32] === '1'));
check('bitsetSetBit', bitAt, changesBit(bitset.bitsetSetBit, '1'));
check('bitsetClearBit', bitAt, changesBit(bitset.bitsetClearBit, '0'));
const wordAndBit = (n) => { const w = Uint32Array.of(...words(n), int(0, 0xffffffff)); return [w, int(0, w.length - 1), int(0, 31)]; };
check('bitsetTestWord', wordAndBit, (w, i, bit) => assert.equal(bitset.bitsetTestWord(w, i, bit), binary(w[i])[bit] === '1'));
check('bitsetSetWord', wordAndBit, (w, i, bit) => changesBit((v) => { bitset.bitsetSetWord(v, i, bit); return true; }, '1')(w, i * 32 + bit));
check('bitsetClearWord', wordAndBit, (w, i, bit) => changesBit((v) => { bitset.bitsetClearWord(v, i, bit); return true; }, '0')(w, i * 32 + bit));
const ones = (w) => [...w].flatMap((x) => binary(x)).filter((d) => d === '1').length;
check('popcnt32', () => [pick([0, 1 << int(0, 30), 0x80000000, 0xffffffff, int(0, 0xffffffff)])], (x) => assert.equal(bitset.popcnt32(x), ones([x])));
check('bitsetPopcountWrap', (n) => [words(n * 4)], (w) => assert.equal(bitset.bitsetPopcountWrap(w), ones(w)));

// ---------- crypto ----------

const LENGTHS = [0, 1, 31, 32, 33, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129];
const message = (n) => { const b = anyBytes(int(0, 1) ? int(0, n) : pick(LENGTHS)); return int(0, 5) ? inside(b) : [b, ...range(b)]; };
const sha256 = (b) => crypto.createHash('sha256').update(b).digest();
check('sha256Range', (n) => [...message(n), ...output(32)], (b, start, end, out, at) => writes(out, at, validRange(b, start, end) ? sha256(b.subarray(start, end)) : null, () => codec.sha256Range(b, start, end, out, at)));
check('sha256', (n) => [message(n)[0], ...output(32)], (b, out, at) => writes(out, at, sha256(b), () => codec.sha256(b, out, at)));
check('hmacSha256', (n) => [...message(n), ...message(n), ...output(32)], (key, ks, ke, b, start, end, out, at) => writes(out, at, validRange(key, ks, ke) && validRange(b, start, end) ? crypto.createHmac('sha256', key.subarray(ks, ke)).update(b.subarray(start, end)).digest() : null, () => codec.hmacSha256(key, ks, ke, b, start, end, out, at)));
check('ctBytesEqRange', (n) => { const [a, i, e] = inside(anyBytes(int(0, n))); const b = a.slice(); if (b.length && int(0, 1)) b[int(0, b.length - 1)] ^= 1 << int(0, 7); return [a, i, b, i, int(0, 9) ? e - i : pick([-1, a.length + 1, I32_MAX, I32_MIN])]; }, (a, i, b, j, n) => assert.equal(codec.ctBytesEqRange(a, i, b, j, n), n >= 0 && i + n <= a.length && j + n <= b.length && str(a, i, i + n) === str(b, j, j + n)));

// The docs let these leave `out` partly written when they return -1.
const encodes = (encode, kind) => [
  (n) => { const [b, start, end] = message(n); return [b, start, end, ...output(Buffer.from(b.subarray(start, end)).toString(kind).length)]; },
  (b, start, end, out, at) => writes(out, at, validRange(b, start, end) ? latin1(Buffer.from(b.subarray(start, end)).toString(kind)) : null, () => encode(b, start, end, out, at), true),
];
/** Encoded text, sometimes with one character changed, added or dropped, or with extra padding. */
const encoded = (n, kind) => { const t = Buffer.from(anyBytes(int(0, n))).toString(kind).split(''); const at = int(0, t.length); switch (int(0, 7)) { case 0: t[at] = int(0, 1) ? pick(['=', '+', '/', '-', '_', 'A', 'B', 'g']) : String.fromCharCode(int(0, 255)); break; case 1: t.splice(at, 1); break; case 2: t.push(pick(['=', 'A', '0']).repeat(int(1, 5))); break; case 3: t.splice(at, 0, '='); } const s = t.join(''); return kind === 'hex' && int(0, 1) ? s.toUpperCase() : s; };
const decodes = (decode, kind, valid) => [
  (n) => { const [b, start, end] = inside(latin1(encoded(n, kind))); return [b, ...(int(0, 9) ? [start, end] : range(b)), ...output(Math.floor((end - start) * (kind === 'hex' ? 0.5 : 0.75)))]; },
  (b, start, end, out, at) => { const s = validRange(b, start, end) ? str(b, start, end) : null; const raw = s === null ? null : Buffer.from(s, kind); writes(out, at, raw && valid(s, raw) ? raw : null, () => decode(b, start, end, out, at), true); },
];
const canonical = (kind) => (s, raw) => raw.toString(kind) === s;
check('hexEncode', ...encodes(codec.hexEncode, 'hex'));
check('hexDecode', ...decodes(codec.hexDecode, 'hex', (s) => /^([0-9a-fA-F]{2})*$/.test(s)));
const pastTheEnd = [[new Uint8Array(0), 0, 0, new Uint8Array(4), 1000]];
check('base64Encode', ...encodes(codec.base64Encode, 'base64'), pastTheEnd);
check('base64UrlEncode', ...encodes(codec.base64UrlEncode, 'base64url'), pastTheEnd);
check('base64Decode', ...decodes(codec.base64Decode, 'base64', canonical('base64')), pastTheEnd);
check('base64UrlDecode', ...decodes(codec.base64UrlDecode, 'base64url', canonical('base64url')), pastTheEnd);

// ---------- pool ----------

/** Now and then `off + len` passes 2^31. */
const span = (b) => { const [s, e] = range(b); return int(0, 9) ? { off: s, len: (e - s) | 0 } : { off: int(0, b.length + 1), len: I32_MAX - int(0, 1) }; };
const spanOk = (b, s) => s.off >= 0 && s.len >= 0 && s.off + s.len <= b.length;
const spanText = (b, s) => (spanOk(b, s) ? str(b, s.off, s.off + s.len) : null);
const letters = (n) => Uint8Array.from({ length: int(0, 1 + n / 4) }, () => int(97, 98));
check('poolSpanOk', (n) => { const b = letters(n); return [b, span(b)]; }, (b, s) => assert.equal(pool.poolSpanOk(b, s), spanOk(b, s)));
const pushes = (out, at, bytes, push) => { const before = out.slice(); const fits = bytes !== null && at >= 0 && at + bytes.length <= out.length; const got = push(); if (fits) { assert.deepEqual({ ...got }, { ok: true, off: at, len: bytes.length, next: at + bytes.length }); before.set(bytes, at); } else assert.deepEqual([got.ok, got.next], [false, at]); assert.deepEqual(out, before); };
check('poolPushBytes', (n) => { const b = letters(n); return [...output(b.length), b, ...range(b)]; }, (out, at, b, start, end) => pushes(out, at, validRange(b, start, end) ? b.slice(start, end) : null, () => pool.poolPushBytes(out, at, b, start, end)));
check('poolPushSlice', (n) => { const b = letters(n); return [...output(b.length), b]; }, (out, at, b) => pushes(out, at, b, () => pool.poolPushSlice(out, at, b)));
check('poolCopyOut', (n) => { const b = letters(n); return [...output(b.length), b, span(b)]; }, (out, at, b, s) => pushes(out, at, spanOk(b, s) ? b.slice(s.off, s.off + s.len) : null, () => pool.poolCopyOut(out, at, b, s)));
check('poolSpanEqRange', (n) => { const a = letters(n), b = letters(n); return [a, span(a), b, ...range(b)]; }, (a, s, b, start, end) => assert.equal(pool.poolSpanEqRange(a, s, b, start, end), spanOk(a, s) && validRange(b, start, end) && spanText(a, s) === str(b, start, end)));
check('poolSpanEqSlice', (n) => { const a = letters(n), s = span(a); return [a, s, int(0, 1) && spanOk(a, s) ? a.slice(s.off, s.off + s.len) : letters(n)]; }, (a, s, b) => assert.equal(pool.poolSpanEqSlice(a, s, b), spanText(a, s) === str(b)));
check('poolSpansEq', (n) => { const a = letters(n); return [a, span(a), span(a)]; }, (a, s, t) => assert.equal(pool.poolSpansEq(a, s, t), spanOk(a, s) && spanText(a, s) === spanText(a, t)));

// ---------- hash ----------

check('fnv1a32', (n) => inside(anyBytes(int(0, n))), (b, start, end) => assert.equal(hash.fnv1a32(b, start, end), Number(b.subarray(start, end).reduce((h, x) => ((h ^ BigInt(x)) * 0x01000193n) & 0xffffffffn, 0x811c9dc5n))));
check('murmur3Mix32', () => [pick([0, 1, 0x80000000, 0xffffffff, int(0, 0xffffffff)])], (k) => { let h = BigInt(k); h = ((h ^ (h >> 16n)) * 0x85ebca6bn) & 0xffffffffn; h = ((h ^ (h >> 13n)) * 0xc2b2ae35n) & 0xffffffffn; assert.equal(hash.murmur3Mix32(k), Number(h ^ (h >> 16n))); });
// These keys have the four largest hashes, 0xffffffff down to 0xfffffffc, so their probes pass 2^32.
const LAST_KEYS = [857579651, -606117695, -1567261820, -1467779156];
check('flatMapI32', (n) => [int(1, 9), many(int(0, n), () => [int(0, 4) ? int(-3, 9) : pick(LAST_KEYS), pick([null, int(0, 99), int(0, 99)])])], (size, steps) => {
  const keys = new Int32Array(size), vals = new Int32Array(size), states = new Uint8Array(size), simple = new Map();
  for (const [key, val] of steps) {
    if (val === null) { // remove
      const at = hash.flatMapI32Find(keys, states, key);
      if (simple.delete(key)) states[at] = 2; else assert.equal(at, -1);
      continue;
    }
    const at = hash.flatMapI32Insert(keys, vals, states, key, val);
    if (simple.has(key) || simple.size < size) { simple.set(key, val); assert.deepEqual([keys[at], vals[at]], [key, val]); } else assert.equal(at, -1);
    for (const k of [...LAST_KEYS, ...many(15, (_, i) => i - 4)]) { const found = hash.flatMapI32Find(keys, states, k); assert.equal(found < 0 ? undefined : vals[found], simple.get(k)); }
  }
}, [[3, [[0, 1], [1, 1], [LAST_KEYS[0], 1]]]]);

// ---------- dfa ----------

const STATES = 3;
const table = () => Int32Array.from({ length: STATES * 256 }, () => (int(0, 9) ? int(0, STATES - 1) : -1));
const machine = (n) => [table(), Uint8Array.from({ length: STATES }, () => pick([0, 1, 7, 255])), anyBytes(int(0, n))];
const runs = (trans, accept, b) => { let s = 0; for (const x of b) { s = trans[s * 256 + x]; if (s < 0) return 0; } return accept[s]; };
check('dfaRunRange', (n) => { const [t, a, b] = machine(n); return [t, a, b, ...(int(0, 4) ? [0, b.length] : range(b))]; }, (t, a, b, start, end) => assert.equal(dfa.dfaRunRange(t, a, STATES, b, start, end), validRange(b, start, end) ? runs(t, a, b.subarray(start, end)) : 0));
check('dfaMatch', machine, (t, a, b) => assert.equal(dfa.dfaMatch(t, a, STATES, b), runs(t, a, b)));
check('dfaInitDead', () => [table()], (t) => { dfa.dfaInitDead(t); assert.ok(t.every((x) => x === -1)); });
const builds = (build, bytesOf) => (t, state, ...rest) => { const want = t.slice(); if (state >= 0 && state < t.length / 256) for (const b of bytesOf(...rest)) want[state * 256 + b] = rest.at(-1); build(t, state, ...rest); assert.deepEqual(t, want); };
/** The last state of the largest table that `dfaRunRange` accepts. */
const largest = (...rest) => [[new Int32Array(4096 * 256).fill(-1), 4095, ...rest, 1]];
const anyState = () => (int(0, 5) ? int(0, STATES - 1) : pick([-1, STATES, I32_MAX, I32_MIN]));
const anyByte = () => (int(0, 5) ? int(0, 255) : pick([-1, 0, 255, 256, I32_MAX]));
check('dfaSetByte', () => [table(), anyState(), anyByte(), int(-1, 2)], builds(dfa.dfaSetByte, (b) => (b >= 0 && b <= 255 ? [b] : [])), largest(97));
check('dfaSetRange', () => [table(), anyState(), anyByte(), anyByte(), int(-1, 2)], builds(dfa.dfaSetRange, (lo, hi) => (lo >= 0 && hi <= 255 ? many(Math.max(0, hi - lo + 1), (_, i) => lo + i) : [])), largest(97, 99));
check('dfaSetBytes', (n) => [table(), anyState(), anyBytes(int(0, n)), int(-1, 2)], builds(dfa.dfaSetBytes, (chars) => chars), largest(latin1('az')));

// ---------- Every function has a check ----------

const SKIPPED = /^(JsonTokenKind|slot[A-Z]\w*|hashMix\w+|stateHash\w+)$/; // a constant, the slot pool (it has a model), and hashes with no published definition
const source = fs.readFileSync(new URL(import.meta.url), 'utf8');
for (const [name, module] of Object.entries({ text, json, algo, bitset, codec, pool, hash, dfa }))
  for (const f of Object.keys(module)) if (!SKIPPED.test(f) && !new RegExp(`\\b${name}\\.${f}\\b`).test(source)) results.push(`FAIL ${f} has no check`);

console.log(results.join('\n'));
const failed = results.filter((r) => r.startsWith('FAIL')).length;
console.log(`${results.length} checks, ${failed} failed`);
process.exitCode = failed ? 1 : 0;
