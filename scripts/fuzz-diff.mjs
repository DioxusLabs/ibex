#!/usr/bin/env node
// Track 1: 4-Oracle Differential JS Grammar Fuzzer for ibex3
// Oracles:
//   1. Node.js (V8, ES2024 ground truth)
//   2. ibex3 interpreter
//   3. ibex3 interpreter + IBEX_GC_STRESS=1 (detects missing GC roots)
//   4. ibex3 AOT + UBSan (sampled; detects AOT miscompilation & C UB)
//   5. ibex3 --jit, when the runner has one. Half the programs are hot numeric, array and object
//      code. Each of their functions is also compiled alone with IBEX_JIT_ONLY_FN, because normal
//      admission declines most of them. The JIT must match the interpreter's output, fuel, exit
//      code and the place where a cut budget stops.
//
// Usage:
//   cargo build --release -p ibex-compiler-cli -p ibex-aot-rt && cargo build --release -p ibex-cli --features jit
//   node scripts/fuzz-diff.mjs --iters 2000 --workers 8 --aot-every 10 --seed 1 --out-dir /tmp/fuzz-diff-out
//   --seconds N stops early, --bin-dir DIR tests another build, --no-jit allows a runner without the JIT,
//   --only hot|scenario picks one kind of program, --print SEED writes that hot program to stdout.

import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import vm from 'node:vm';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';

const ROOT = resolve(import.meta.dirname, '..');
const BIN_DIR = isMainThread
  ? resolve(process.argv.includes('--bin-dir') ? process.argv[process.argv.indexOf('--bin-dir') + 1] : join(ROOT, 'target/release'))
  : workerData.binDir;
const IBEX3_BIN = join(BIN_DIR, 'ibex3');
const IBEX3C_BIN = join(BIN_DIR, 'ibex3c');

function parseArgs(argv) {
  const opts = {
    iters: 500,
    workers: 8,
    seed: 0x5eed1234,
    aotEvery: 10,
    timeoutMs: 3000,
    outDir: join(tmpdir(), 'ibex3-fuzz-diff'),
    seconds: Infinity,
    jit: true,
    only: null,
    print: null,
  };
  for (let i = 2; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--iters') opts.iters = Number(argv[++i]);
    else if (a === '--workers') opts.workers = Number(argv[++i]);
    else if (a === '--seed') opts.seed = Number(argv[++i]) >>> 0;
    else if (a === '--aot-every') opts.aotEvery = Number(argv[++i]);
    else if (a === '--timeout') opts.timeoutMs = Number(argv[++i]);
    else if (a === '--out-dir') opts.outDir = resolve(argv[++i]);
    else if (a === '--seconds') opts.seconds = Number(argv[++i]);
    else if (a === '--bin-dir') i++;
    else if (a === '--no-jit') opts.jit = false;
    else if (a === '--only') opts.only = argv[++i];
    else if (a === '--print') opts.print = Number(argv[++i]) >>> 0;
    else throw new Error(`unknown flag: ${a}`);
  }
  return opts;
}

class Rng {
  constructor(seed) {
    this.s = (seed >>> 0) || 0x9e3779b9;
  }
  u32() {
    let x = this.s;
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    this.s = x >>> 0;
    return this.s;
  }
  int(n) {
    return n <= 0 ? 0 : this.u32() % n;
  }
  bool(p = 0.5) {
    return (this.u32() / 0x100000000) < p;
  }
  pick(arr) {
    return arr[this.int(arr.length)];
  }
}

// ---------- Structured Adversarial ES2024 Program Generator ----------

const HARNESS_PRELUDE = `"use strict";
const __log = [];
function __rec(tag, v) {
  try {
    if (v === undefined) __log.push(tag + ":undef");
    else if (v === null) __log.push(tag + ":null");
    else if (typeof v === "number") __log.push(tag + ":" + (Object.is(v, -0) ? "-0" : String(v)));
    else if (typeof v === "bigint") __log.push(tag + ":" + v.toString() + "n");
    else if (typeof v === "symbol") __log.push(tag + ":" + String(v));
    else if (typeof v === "string") __log.push(tag + ":" + JSON.stringify(v));
    else if (typeof v === "boolean") __log.push(tag + ":" + v);
    else if (Array.isArray(v)) __log.push(tag + ":A" + v.length + ":" + v.map(x => typeof x === "bigint" ? x + "n" : String(x)).join(","));
    else __log.push(tag + ":" + typeof v + ":" + Object.prototype.toString.call(v));
  } catch (e) {
    __log.push(tag + ":REC_ERR:" + (e && e.name ? e.name : typeof e));
  }
}
function __try(tag, fn) {
  try { __rec(tag, fn()); }
  catch (e) { __log.push(tag + ":THROW:" + (e && e.name ? e.name : typeof e)); }
}
function __gcNoise(n) {
  let a = [];
  for (let i = 0; i < n; i++) a.push({ i, s: "x" + i });
  return a.length;
}
`;

function genHostileCoerce(rng, kind) {
  const act = rng.int(5);
  const side =
    act === 0 ? '__gcNoise(12);' :
    act === 1 ? 'throw new RangeError("h");' :
    act === 2 ? 'throw new TypeError("t");' :
    act === 3 ? '__gcNoise(4);' :
    '';
  if (kind === 'num') {
    const val = rng.pick(['0', '1', '2', '-1', '3', 'NaN', 'Infinity', '"2"']);
    return `{ valueOf() { ${side} return ${val}; } }`;
  }
  const str = rng.pick(['"0"', '"1"', '"a"', '"b"', '"length"', '"lastIndex"', '"k"']);
  return `{ toString() { ${side} return ${str}; } }`;
}

function genArrayScenario(rng, id) {
  const recvKind = rng.int(6);
  const setup =
    recvKind === 0 ? `const a${id} = [1, 2, 3, 4];` :
    recvKind === 1 ? `const a${id} = [1, , 3, , 5];` :
    recvKind === 2 ? `const a${id} = [10, 20, 30]; Object.defineProperty(a${id}, 1, { get() { __gcNoise(6); return 99; }, set(v) { __rec("s${id}", v); }, configurable: true });` :
    recvKind === 3 ? `const a${id} = Object.freeze([7, 8, 9]);` :
    recvKind === 4 ? `const a${id} = { length: 4, 0: "a", 1: "b", 3: "d" };` :
    `const a${id} = ${rng.pick(['"abcd"', '42', 'true'])};`;

  const meth = rng.pick([
    'push', 'pop', 'shift', 'unshift', 'slice', 'splice', 'concat', 'flat',
    'flatMap', 'indexOf', 'lastIndexOf', 'includes', 'at', 'copyWithin',
    'fill', 'sort', 'toSorted', 'toReversed', 'join', 'some', 'every', 'filter', 'map', 'reduce',
  ]);
  const hNum = genHostileCoerce(rng, 'num');
  const hNum2 = genHostileCoerce(rng, 'num');
  let call;
  if (['push', 'unshift'].includes(meth)) call = `Array.prototype.${meth}.call(a${id}, "x", ${hNum})`;
  else if (['pop', 'shift', 'toReversed'].includes(meth)) call = `Array.prototype.${meth}.call(a${id})`;
  else if (['slice', 'splice', 'copyWithin'].includes(meth)) call = `Array.prototype.${meth}.call(a${id}, ${hNum}, ${hNum2})`;
  else if (meth === 'fill') call = `Array.prototype.fill.call(a${id}, "z", ${hNum}, ${hNum2})`;
  else if (['indexOf', 'lastIndexOf', 'includes'].includes(meth)) call = `Array.prototype.${meth}.call(a${id}, ${rng.pick(['2', '"b"', '99', 'undefined'])}, ${hNum})`;
  else if (meth === 'at') call = `Array.prototype.at.call(a${id}, ${hNum})`;
  else if (meth === 'flat') call = `Array.prototype.flat.call(a${id}, ${hNum})`;
  else if (meth === 'concat') call = `Array.prototype.concat.call(a${id}, [100, 200])`;
  else if (meth === 'join') call = `Array.prototype.join.call(a${id}, ${genHostileCoerce(rng, 'str')})`;
  else if (['sort', 'toSorted'].includes(meth)) call = `Array.prototype.${meth}.call(a${id}, (x, y) => { __gcNoise(3); return String(x) < String(y) ? -1 : String(x) > String(y) ? 1 : 0; })`;
  else if (meth === 'flatMap') call = `Array.prototype.flatMap.call(a${id}, (v, i) => { __gcNoise(3); return [v, i]; })`;
  else if (meth === 'reduce') call = `Array.prototype.reduce.call(a${id}, (acc, v) => { __gcNoise(2); return String(acc) + ":" + String(v); }, "0")`;
  else call = `Array.prototype.${meth}.call(a${id}, (v, i) => { __gcNoise(2); return i % 2 === 0; })`;

  return `${setup}
__try("arr${id}", () => ${call});
__try("arr${id}_set", () => { a${id}[${rng.pick(['0', '1', '2'])}] = 77; return a${id}[1]; });
__try("arr${id}_len", () => a${id}.length);`;
}

function genArrayFromGroupBy(rng, id) {
  const customCtor = rng.bool(0.5);
  const throwInMap = rng.bool(0.2);
  return `__try("af${id}", () => {
  let n = 0;
  const it = { [Symbol.iterator]() {
    let i = 0;
    const xs = ["p", "q", "r", "s"];
    return {
      next() { __gcNoise(4); return i < xs.length ? { value: xs[i++], done: false } : { value: undefined, done: true }; },
      return() { n++; return { done: true }; }
    };
  }};
  function C${id}() { this.k = "c"; }
  const out = ${customCtor ? `Array.from.call(C${id}, it,` : 'Array.from(it,'} (v, i) => {
    __gcNoise(4);
    ${throwInMap ? 'if (i === 2) throw new TypeError("map");' : ''}
    return v + i;
  });
  return [n, out.length, out[0], out[1], out.k || ""];
});
__try("gb${id}", () => {
  const m = Map.groupBy("abcde", (c, i) => { __gcNoise(3); return i % 2; });
  const o = Object.groupBy([1, 2, 3, 4], (x) => { __gcNoise(3); return x % 2 === 0 ? "e" : "o"; });
  return [m.get(0).join(""), m.get(1).join(""), o.e.join(""), o.o.join("")];
});`;
}

function genDescriptorAndByVal(rng, id) {
  const hKey1 = genHostileCoerce(rng, 'str');
  const hKey2 = genHostileCoerce(rng, 'str');
  return `__try("desc${id}", () => {
  const o = { a: 1, b: 2 };
  const arr = [10, 20, 30];
  Object.defineProperty(arr, 0, { value: 10, writable: ${rng.bool()}, configurable: true });
  const d1 = Object.getOwnPropertyDescriptor(o, ${hKey1});
  const d2 = Object.getOwnPropertyDescriptor(arr, ${hKey2});
  const d3 = Object.getOwnPropertyDescriptor(/abc/g, ${genHostileCoerce(rng, 'str')});
  return [d1 ? d1.value : -1, d2 ? d2.value : -1, d3 ? d3.value : -1];
});
__try("bv${id}", () => {
  const o = { a: 11, b: 22, "0": 33, "1": 44 };
  const v1 = o[${genHostileCoerce(rng, 'str')}];
  o[${genHostileCoerce(rng, 'str')}] = 55;
  return [v1, o.a, o.b, o[0], o[1]];
});`;
}

function genGeneratorScenario(rng, id) {
  const isAsync = rng.bool(0.5);
  const badProto = rng.bool(0.4);
  if (!isAsync) {
    return `__try("gen${id}", () => {
  function* g(x) {
    try {
      __gcNoise(5);
      const a = yield x + 1;
      yield* [a || 10, x + 2];
      return 99;
    } finally {
      __rec("gf${id}", 1);
    }
  }
  ${badProto ? 'g.prototype = 123;' : ''}
  const it = g(5);
  const pOk = Object.getPrototypeOf(it) === (${badProto ? 'Object.getPrototypeOf((function*(){})())' : 'g.prototype'});
  const r1 = it.next();
  const r2 = it.next(42);
  const r3 = ${rng.bool(0.5) ? 'it.return(7)' : 'it.next()'};
  return [pOk, r1.value, r2.value, r3.value, r3.done];
});`;
  }
  return `__try("agen${id}", () => {
  async function* ag() { __gcNoise(5); yield 1; yield 2; }
  ${badProto ? 'ag.prototype = null;' : ''}
  const it = ag();
  return Object.getPrototypeOf(it) === (${badProto ? 'Object.getPrototypeOf((async function*(){})())' : 'ag.prototype'});
});`;
}

function genClassAndShapeScenario(rng, id) {
  const hKey = genHostileCoerce(rng, 'str');
  const propCount = 4 + rng.int(12);
  let adds = '';
  for (let i = 0; i < propCount; i++) adds += `o.p${i} = ${i}; `;
  return `__try("cls${id}", () => {
  class Base {
    #secret = 10;
    constructor(v) { this.v = v; this.nt = new.target === Sub; }
    read() { return this.#secret + this.v; }
  }
  class Sub extends Base {
    [${hKey}]() { __gcNoise(4); return super.read() * 2; }
  }
  const s = new Sub(5);
  const o = {};
  ${adds}
  delete o.p1;
  o.p1 = 999;
  const ks = [];
  for (const k in o) ks.push(k);
  return [s.nt, s.read(), typeof s.a, ks.length, o.p1];
});`;
}

function genProxyScenario(rng, id) {
  const revokeMid = rng.bool(0.4);
  const trapThrows = rng.bool(0.25);
  return `__try("prx${id}", () => {
  const target = { a: 1, b: 2 };
  const log = [];
  const { proxy, revoke } = Proxy.revocable(target, {
    get(t, p, r) {
      __gcNoise(4);
      log.push("g:" + String(p));
      ${trapThrows ? 'if (p === "b") throw new RangeError("tr");' : ''}
      return Reflect.get(t, p, r);
    },
    set(t, p, v, r) {
      __gcNoise(4);
      log.push("s:" + String(p));
      return Reflect.set(t, p, v, r);
    },
    has(t, p) { log.push("h:" + String(p)); return p in t; },
    ownKeys(t) { log.push("k"); return Reflect.ownKeys(t); }
  });
  const a = proxy.a;
  proxy.c = 3;
  ${revokeMid ? 'revoke();' : ''}
  const b = proxy.b;
  const hasC = "c" in proxy;
  const ks = Object.keys(proxy);
  return [a, b, hasC, ks.join(","), log.join("|")];
});`;
}

function genTypedArrayScenario(rng, id) {
  const isBig = rng.bool(0.5);
  if (isBig) {
    return `__try("ta${id}", () => {
  const a = new BigInt64Array([1n, -2n, 3n, 4n, 0n]);
  const b = new BigUint64Array([0n, 5n, 10n]);
  a.sort();
  const s = a.subarray(1, 4).join(":");
  return [s, b.join(${genHostileCoerce(rng, 'str')})];
});`;
  }
  return `__try("ta${id}", () => {
  const buf = new ArrayBuffer(16);
  const dv = new DataView(buf);
  dv.setInt32(0, 0x12345678, false);
  dv.setFloat64(8, -3.5, true);
  const u = new Uint8ClampedArray([255, 300, -5, 2.5, 3.5]);
  const f = new Float64Array([NaN, -0, 0, 5, -2]);
  f.sort();
  return [dv.getInt32(0, false), dv.getFloat64(8, true), u.join(","), f.subarray(0, 4).join(",")];
});`;
}

function genRegExpScenario(rng, id) {
  const pat = rng.pick([
    '/(?:a|ab)(c)?/g',
    '/([a-z]+)-(\\d+)/gi',
    '/(?<=\\w)\\d+/g',
    '/(?!\\db)/gm',
    '/^foo$/gm',
    '/[\\u{1F600}-\\u{1F64F}]/gu',
    '/a+/y',
    '/(a*)b\\1/',
  ]);
  const inp = rng.pick([
    '"abc-12 def-34"',
    '"foo\\nbar\\nfoo"',
    '"1_0caZ02\\nX"',
    '"😀a😃b"',
    '"aaabaaa"',
  ]);
  return `__try("re${id}", () => {
  const r = ${pat};
  const m1 = r.exec(${inp});
  const m2 = r.exec(${inp});
  const t = /[a-z]/.test(${rng.bool(0.4) ? genHostileCoerce(rng, 'str') : inp});
  const rep = ${inp}.replace(${pat}, (m) => { __gcNoise(3); return "[" + m + "]"; });
  return [m1 ? m1[0] + "@" + m1.index : "null", m2 ? m2[0] + "@" + m2.index : "null", r.lastIndex, t, rep];
});`;
}

function genJsonScenario(rng, id) {
  const useReviver = rng.bool(0.6);
  return `__try("json${id}", () => {
  const raw = '{"a":[1,2,{"b":"hi\\u0021","c":true,"d":null}],"e":-0,"f":3.5}';
  const parsed = JSON.parse(raw${useReviver ? ', function(k, v) { __gcNoise(3); if (k === "b") return v + "!"; if (k === "c") return undefined; return v; }' : ''});
  const obj = { x: parsed, toJSON() { __gcNoise(3); return { ok: this.x.a.length, e: this.x.e }; } };
  const s = JSON.stringify(obj, (k, v) => { __gcNoise(2); return typeof v === "number" ? v + 1 : v; }, 1);
  return [s.length, s];
});`;
}

function genTryFinallyAndClosures(rng, id) {
  const throwInFinally = rng.bool(0.4);
  return `__try("tf${id}", () => {
  const fns = [];
  for (let i = 0; i < 6; i++) {
    fns.push(() => { __gcNoise(2); return i * i; });
  }
  let state = "";
  try {
    state += "T";
    throw new TypeError("inner");
  } catch (e) {
    state += "C:" + e.name;
    if (${rng.bool(0.5)}) throw new RangeError("rethrow");
  } finally {
    __gcNoise(6);
    state += "F";
    ${throwInFinally ? 'throw new URIError("fin");' : ''}
  }
  return [state, fns.map(f => f()).join(",")];
});`;
}

function genCollectionsAndStrings(rng, id) {
  return `__try("col${id}", () => {
  const m = new Map();
  const s = new Set();
  const wm = new WeakMap();
  const k1 = { id: 1 }, k2 = { id: 2 };
  m.set(-0, "zero"); m.set(NaN, "nan"); m.set(k1, "k1");
  s.add(-0); s.add(+0); s.add(NaN); s.add(NaN);
  wm.set(k1, [1, 2, 3]); wm.set(k2, "val2");
  __gcNoise(20);
  const str = ("  hello-😀-world  ").slice(1, 16).trim().replaceAll("-", "_");
  return [m.get(0), m.get(NaN), m.get(k1), s.size, wm.get(k1).length, wm.get(k2), str, str.length];
});`;
}

const GENERATORS = [
  genArrayScenario,
  genArrayFromGroupBy,
  genDescriptorAndByVal,
  genGeneratorScenario,
  genClassAndShapeScenario,
  genProxyScenario,
  genTypedArrayScenario,
  genRegExpScenario,
  genJsonScenario,
  genTryFinallyAndClosures,
  genCollectionsAndStrings,
];

function generateProgram(seed) {
  const rng = new Rng(seed);
  const count = 3 + rng.int(4); // 3..6 composed scenarios per program
  const parts = [HARNESS_PRELUDE];
  for (let i = 0; i < count; i++) {
    const gen = rng.pick(GENERATORS);
    parts.push(gen(rng, i));
  }
  parts.push('console.log(__log.join("\\n"));');
  return parts.join('\n');
}

// ---------- Hot programs for the JIT ----------
// Typed, loopy functions. Each is warmed on one kind of argument and then called with others, so
// compiled code is entered, left through its guards and compiled again. Generated functions come
// first in the source, which makes their function ids 1..n for IBEX_JIT_ONLY_FN.
//
// A wrong value is only found if it reaches the output. So note() records exact values as they are
// made, running totals are reset before NaN or Infinity can swallow them, early returns are rare,
// and later calls change one argument at a time, so that the other guards still hold.
//
// The arm64 backend leaves compiled code at every array literal, plain call, captured variable and
// most built-in calls (LLP 0032.009), and a function that leaves 18 times is never compiled again.
// So most functions are steady: they avoid those, take every array and object as a parameter, and
// store what they compute into `out`. The expressions marked OFTEN LEAVES are for the others.

const HOT_LITERALS = {
  int: ['0', '1', '-1', '2', '3', '7', '31', '32', '255', '256', '65535', '1073741823', '-1073741824', '2147483647', '-2147483648', '4294967295'],
  num: ['0', '1', '-1', '3', '2147483647', '-2147483648', '0.5', '-0', '1.5', '-2.25', '1e21', '1e-7', 'NaN', 'NaN', 'Infinity', '-Infinity', '9007199254740993', '4294967296.5', '6442450944', '5e-324'],
  str: ['""', '"a"', '"abc"', '"7"', '"x\\u00e9"', '"\\u4e2d\\u6587"', '"hello world"', '"-0"', '"length"'],
  bool: ['true', 'false'],
  arr: ['[1, 2, 3, 4]', '[5, 6, 7, 8, 9, 10, 11, 12]', '[0]', '[]', '[3, 1, 2, -5, 100]', '[1, , 3]', '["a", 2, null, 4]', '[1, 2, 2.5, 4]'],
  darr: ['[0.5, 1.5, 2.5]', '[1.25, -0, NaN, 4.5, 1e9]', '[0.1, 0.2, 0.3, 0.4, 0.5, 0.6]'],
  obj: ['{ x: 1, y: 2, z: 3 }', '{ x: 0.5, y: -1, z: 9 }', '{ y: 4, x: 5, z: 6 }', '{ x: "s", y: 1, z: null }', '{ x: 1, y: 2, z: 3, w: 4 }', 'new P(1, 2)', 'new P(1, 2)', 'new P(0.5, "q")', 'new Q(3, 4)', '{ x: 1, get y() { return this.x + 1; }, set y(v) { this.x = v; }, z: 0 }'],
  inst: ['new P(1, 2)', 'new P(1, 2)', 'new P(3, 0.5)', 'new Q(3, 4)'],
  // Held in variables that never change, so that the JIT can fold them.
  fold: ['-8', '-1', '6442450944.5', '4294967295', '-2147483649', '3000000000', '7', '31', '0.5', '1e15', '-0'],
  ta: ['new Int32Array([1, -2, 3, 2147483647])', 'new Uint8Array([1, 2, 250, 255, 0])', 'new Float64Array([0.5, -0, NaN, 3])', 'new Uint32Array([4294967295, 1, 2])', 'new Float32Array([0.1, 2, 3])', 'new Int8Array([-1, 127, -128, 5])', 'new Uint16Array(6)'],
};
const HOT_KINDS = ['int', 'int', 'num', 'num', 'str', 'bool', 'arr', 'darr', 'obj', 'inst', 'ta'];
const HOT_WARM = {
  ...HOT_LITERALS,
  num: ['1.5', '2.5', '-0.75', '3', '1000.25'],
  int: ['1', '2', '5', '-3', '100'],
  arr: ['[1, 2, 3, 4]', '[5, 6, 7, 8, 9, 10, 11, 12]', '[3, 1, 2, -5, 100]', '[1, 2, 2.5, 4]'],
  obj: ['{ x: 1, y: 2, z: 3 }', '{ x: 0.5, y: -1, z: 9 }'],
  inst: ['new P(1, 2)', 'new P(3, 0.5)'],
};

const HOT_SUFFIX = `class P { constructor(x, y) { this.x = x; this.y = y; } get z() { return this.x; } set z(v) { this.y = v; } sum(k) { return this.x + k; } }
class Q extends P { constructor(x, y) { super(y, x); this.w = 1; } }
const log = [], OUT = new Float64Array(32); let sum = 0; const F = new Float64Array(1), U = new Uint32Array(F.buffer);
function note(v) {
  if (typeof v === "number") { F[0] = v; sum = v !== v ? (sum + 7) | 0 : (Math.imul(sum ^ U[0], 31) + U[1]) | 0; }
  else sum = (Math.imul(sum, 33) + num(v) + 1) | 0;
}
function tame(v) { return v < 1e9 && v > -1e9 ? v : 1.25; }
function num(v) { return typeof v === "number" ? v : typeof v === "string" ? v.length : v === true ? 1 : 0; }
function show(v) { return typeof v === "number" ? (Object.is(v, -0) ? "-0" : String(v)) : typeof v + " " + String(v); }
function go(tag, f, keep) {
  let r;
  try { r = show(f()); } catch (e) { r = "threw " + (e instanceof Error ? e.name : show(e)); }
  for (let i = 0; i < r.length; i++) sum = (Math.imul(sum, 31) + r.charCodeAt(i)) | 0;
  for (let i = 0; i < 32; i++) note(OUT[i]);
  OUT.fill(0);
  if (keep) log.push(tag + "=" + r.slice(0, 120));
}
`;

// Replace something compiled code may have assumed.
const HOT_CHANGES = [
  // genHotProgram picks the first for users of sum() and the second for users of z.
  'P.prototype.sum = function (k) { return this.y - k; };',
  'Object.defineProperty(P.prototype, "z", { get() { return 42; }, set(v) { this.x = 1; }, configurable: true });',
  'Object.defineProperty(P.prototype, "x", { get() { return 5; }, set(v) {}, configurable: true });',
  'Q.prototype.sum = (k) => k * 2;',
  'num = (v) => (v === 1 ? 2 : 0);',
  'Math.abs = (v) => 9;',
];

function genHotProgram(seed, functions = 0) {
  const rng = new Rng(Math.imul(seed, 2654435761) >>> 0);
  const p = (x) => rng.bool(x);
  const pick = (a) => rng.pick(a);
  const lit = (kind) => {
    const text = pick(HOT_LITERALS[kind]);
    return text[0] === '-' || text[0] === '{' ? `(${text})` : text;
  };
  const funcs = [];
  let uid = 0;

  function genFunction(idx) {
    const params = Array.from({ length: 1 + rng.int(4) }, (_, i) => ({ name: `p${i}`, kind: pick(HOT_KINDS) }));
    const scope = [...params];
    const loopVars = [];
    const fancy = p(0.25); // allocation, callbacks, iterators, try and switch
    const local = (kind) => {
      if (fancy || !/^(arr|darr|obj|inst|ta)$/.test(kind)) return lit(kind);
      const name = `k${uid++}`;
      params.push({ name, kind });
      scope.unshift(params[params.length - 1]);
      return name;
    };
    const tame = (pad) => (fancy ? `${pad}acc = tame(acc);\n` : `${pad}if (!(acc < 1e9 && acc > -1e9)) acc = 1.25;\n`);
    const note = (x, kind) => (fancy ? `note(${x});` : `out[n++ & 31] = ${kind === 'bool' ? `(${x} ? 1 : 2)` : x} - 0;`);
    // A failed guard hands the rest of the call to the interpreter, so short functions test more.
    let budget = p(0.7) ? 2 + rng.int(4) : 6 + rng.int(12);
    let inTry = false;
    let weight = 1;

    const v = (kind) => {
      const names = scope.filter((x) => x.kind === kind || (kind === 'num' && x.kind === 'int'));
      return names.length && p(0.93) ? pick(names).name : local(kind);
    };
    const folds = [];
    const c = () => (folds.length ? pick(folds) : lit('int'));
    const mutable = (kind) => scope.filter((x) => x.kind === kind && !loopVars.includes(x.name));
    const index = () => loopVars.length && p(0.75)
      ? pick([(i) => i, (i) => i, (i) => i, (i) => `(${i} & 3)`, (i) => `(${i} & 1)`, (i) => (p(0.4) ? `${i} + 1` : i), (i) => (fancy ? `${i} - 1` : i)])(pick(loopVars))
      : pick(fancy ? ['0', '1', '2', '3', '-1', '1.5', '100', v('int'), `(${v('int')} & 3)`] : [`(${v('int')} & 1)`]);
    // A huge index would make a later join walk billions of holes.
    const writeIndex = () => loopVars.length && p(0.75)
      ? pick([(i) => i, (i) => `(${i} & 1)`, (i) => (p(0.4) ? `${i} + 1` : i)])(pick(loopVars))
      : pick(fancy ? ['0', '1', '3', '-1', '12', `(${v('int')} & 7)`] : ['0', '1', '2', `(${v('int')} & 1)`]);
    const call = () => {
      const each = 6 ** loopVars.length;
      const ready = funcs.filter((f) => f.weight * each < 60);
      if (!ready.length) return v('num');
      const f = pick(ready);
      weight += f.weight * each;
      return `num(${f.name}(out, n, ${f.params.map((q) => (p(0.93) ? v(q.kind) : v(pick(HOT_KINDS)))).join(', ')}))`;
    };

    function expr(kind, depth = 0) {
      if (depth > 3 || p(0.22)) return v(kind);
      const e = (k) => expr(k, depth + 1);
      const o = () => v('obj');
      const choices = {
        int: [
          () => `((${e('num')}) | 0)`,
          () => `((${e('num')} * ${pick(['4294967296.5', '3000000000', '-1e15', '0.5'])}) | 0)`,
          () => `(${e('int')} ${pick(['&', '|', '^', '<<', '>>', '>>>'])} ${e('int')})`,
          () => `(${v('int')} ${pick(['<<', '>>', '>>>', '>>>'])} ${pick(['0', '0', '1', '3', '31'])})`,
          () => `(${c()} ${pick(['|', '>>', '>>>', '<<', '&'])} ${pick(['0', '1', '3', c()])})`,
          () => `((${v('num')} * ${v('num')}) | 0)`,
          () => `(${e('bool')} ${pick(['|', '&', '^', '>>'])} ${pick(['0', '1'])})`,
          () => `((${e('int')} ${pick(['+', '-', '*'])} ${e('int')}) | 0)`,
          () => `Math.imul(${e('int')}, ${e('int')})`,
          () => `${v('arr')}.length`,
          () => `${v('str')}.length`,
          () => `${v('str')}.charCodeAt(${index()})`,
          () => `(~${e('int')})`,
          () => `(${e('int')} % ${pick(['2', '3', '7', '-5', '16', e('int')])})`,
          () => `(${e('bool')} ? ${e('int')} : ${e('int')})`,
          () => /* OFTEN LEAVES */ `Math.clz32(${e('num')})`,
          () => `(-${e('int')})`,
          () => /* OFTEN LEAVES */ `${v('str')}.indexOf(${e('str')})`,
        ],
        num: [
          () => e('int'),
          () => `(${v('num')} ${pick(['+', '-', '*'])} ${c()})`,
          () => `(+(${v('num')} ${pick(['<', '>=', '==='])} ${v('num')}))`,
          () => `((${e('int')} >>> ${pick(['0', '0', '1'])}) ${pick(['+', '*', '/'])} ${v('num')})`,
          () => `${v('inst')}.sum(${e('num')} - 0)`,
          () => `${v('inst')}.${pick(['x', 'z', 'z'])}`,
          () => `(${e('num')} ${pick(['+', '-', '*', '/', '%'])} ${e('num')})`,
          () => `(${e('num')} ${pick(['+', '-', '*', '/'])} ${e('num')})`,
          () => `Math.${pick(fancy ? ['trunc', 'round', 'sign', 'fround', 'ceil'] : ['floor', 'floor', 'abs', 'sqrt'])}(${e('num')})`,
          () => `Math.${pick(['min', 'max'])}(${e('num')}, ${e('num')})`,
          () => `${v('darr')}[${index()}]`,
          () => `${v('arr')}[${index()}]`,
          () => `${v('ta')}[${index()}]`,
          () => `${o()}.${pick(['x', 'y', 'z'])}`,
          () => { const at = p(0.5) ? v('inst') : o(); return `(${at} instanceof P ? ${at.startsWith('new') || at.startsWith('(') ? 'P.prototype' : at}.sum(${e('num')}) : 1)`; },
          () => `(-${e('num')})`,
          () => `(${e('bool')} ? ${e('num')} : ${e('num')})`,
          () => /* OFTEN LEAVES */ `(+${e(pick(['str', 'bool', 'num']))})`,
          () => /* OFTEN LEAVES */ call(),
          () => `${v('ta')}.length`,
          () => `(${e('num')} ?? 1)`,
        ],
        bool: [
          () => `(${e('num')} ${pick(['<', '>', '<=', '>=', '===', '!==', '=='])} ${e('num')})`,
          () => `(${v('num')} ${pick(['<', '>', '<=', '>='])} ${v('num')})`,
          () => `(${e('int')} ${pick(['<', '>', '<=', '>=', '===', '!=='])} ${e('int')})`,
          () => `(!${e(pick(HOT_KINDS))})`,
          () => `(${e('bool')} ${pick(['&&', '||'])} ${e('bool')})`,
          () => /* OFTEN LEAVES */ `(${e('str')} ${pick(['<', '===', '!==', '>'])} ${e('str')})`,
          () => `(typeof ${v(pick(HOT_KINDS))} === ${pick(['"number"', '"string"', '"object"'])})`,
          () => /* OFTEN LEAVES */ `(${index()} in ${v('arr')})`,
          () => `(${o()} instanceof ${pick(['P', 'Q'])})`,
          () => /* OFTEN LEAVES */ `Object.is(${e('num')}, ${e('num')})`,
        ],
        str: [
          () => /* OFTEN LEAVES */ `(${e('str')} + ${e(pick(['str', 'num', 'int', 'bool']))})`,
          () => /* OFTEN LEAVES */ `String(${e('num')})`,
          () => /* OFTEN LEAVES */ `${v('str')}.slice(${e('int')}, ${e('int')})`,
          () => /* OFTEN LEAVES */ `(${v('str')}[${index()}] + "")`,
          () => /* OFTEN LEAVES */ `${v('str')}.charAt(${index()})`,
          () => /* OFTEN LEAVES */ `(typeof ${v(pick(HOT_KINDS))})`,
          () => /* OFTEN LEAVES */ `String.fromCharCode(${e('int')} & 127)`,
          () => /* OFTEN LEAVES */ `${v('arr')}.join(",")`,
          () => `(${e('bool')} ? ${e('str')} : ${e('str')})`,
          () => /* OFTEN LEAVES */ '`${' + e('num') + '}:`',
        ],
        arr: [
          () => v('arr'),
          () => /* OFTEN LEAVES */ `[${e('int')}, ${e('int')}]`,
          () => /* OFTEN LEAVES */ `${v('arr')}.slice(${pick(['0', '1', '-2'])})`,
          () => /* OFTEN LEAVES */ `${v('arr')}.map((q) => q + ${e('int')})`,
          () => /* OFTEN LEAVES */ `${v('arr')}.filter((q) => q !== ${e('int')})`,
          () => /* OFTEN LEAVES */ `[...${v('arr')}, ${e('num')}]`,
        ],
        darr: [() => v('darr'), () => /* OFTEN LEAVES */ `[${e('num')}, ${e('num')}, 0.5]`],
        obj: [
          o,
          () => /* OFTEN LEAVES */ `{ x: ${e('num')}, y: ${e('num')}, z: ${e(pick(HOT_KINDS))} }`,
          () => /* OFTEN LEAVES */ `new P(${e('num')}, ${e('num')})`,
          () => /* OFTEN LEAVES */ `new Q(${e('num')}, ${e('num')})`,
        ],
        inst: [() => v('inst')],
        ta: [() => v('ta')],
      };
      const usable = fancy ? choices[kind] : choices[kind].filter((make) => !/OFTEN LEAVES/.test(String(make)));
      return pick(usable)();
    }

    function stmt(ind) {
      if (budget-- <= 0) return '';
      const pad = '  '.repeat(ind);
      const depth = scope.length;
      const block = (count, tail = '') => {
        let out = '';
        for (let i = 0; i < count; i++) out += stmt(ind + 1);
        scope.length = Math.min(scope.length, depth);
        return `{\n${out}${tail}${pad}}`;
      };
      const loop = () => {
        if (loopVars.length >= 2) return `h ^= ${expr('int')};`;
        const i = `i${uid++}`;
        const limit = pick(['3', '5', '8', `Math.min(${v('arr')}.length, 9)`, `Math.min(${v('ta')}.length, 6)`, `Math.min(${v('str')}.length, 9)`, `Math.min(${v('darr')}.length + 1, 7)`]);
        loopVars.push(i);
        scope.push({ name: i, kind: 'int' });
        weight += 6 ** loopVars.length;
        let out = '';
        for (let k = 1 + rng.int(4); k > 0; k--) out += stmt(ind + 1);
        if (p(0.25)) out += `${pad}  if (${expr('bool')}) ${pick(['break', 'continue'])};\n`;
        if (p(0.3)) out += stmt(ind + 1);
        out += tame(`${pad}  `);
        scope.length = depth;
        loopVars.pop();
        return p(0.8)
          ? `for (let ${i} = 0; ${i} < ${limit}; ${i}++) {\n${out}${pad}}`
          : `for (let ${i} = ${limit} - 1; ${i} >= 0; ${i}--) {\n${out}${pad}}`;
      };
      const numeric = () => { const m = [...mutable('num'), ...mutable('int')]; return m.length ? pick(m).name : 'acc'; };
      const plain = [
        () => { const kind = pick(HOT_KINDS); const name = `v${uid++}`; const text = `let ${name} = ${expr(kind)};`; scope.push({ name, kind }); return text; },
        () => { const kind = pick(['int', 'num', 'num', 'str', 'bool']); const m = mutable(kind); return m.length ? `${pick(m).name} = ${kind === 'str' ? `(${expr('str')}).slice(0, 40)` : expr(kind)};` : `acc += ${expr('num')};`; },
        () => `acc ${pick(['+=', '-=', '+=', '*='])} ${expr('num')};`,
        () => { const kind = pick(['num', 'num', 'int', 'bool', fancy ? 'str' : 'num']); return note(expr(kind), kind); },
        () => note(expr(pick(['num', 'int']))),
        () => `if (${expr('bool')}) ${note(lit('int'))}`,
        () => `h = (Math.imul(h, 31) + ${expr('int')}) | 0;`,
        () => { const m = mutable('int'); return m.length ? `${pick(m).name}${pick(['++', '--'])};` : `h ^= ${expr('int')};`; },
        () => `if (${expr('bool')}) ${block(1 + rng.int(2))}${p(0.4) ? ` else ${block(1 + rng.int(2))}` : ''}`,
        loop,
        loop,
        () => `${v('arr')}[${writeIndex()}] = ${expr(pick(['int', 'int', 'num', fancy ? 'str' : 'num']))};`,
        () => `${v('darr')}[${writeIndex()}] = ${expr('num')} - 0;`,
        () => `${v('ta')}[${index()}] = ${expr('num')} - 0;`,
        () => `${v(pick(['obj', 'inst']))}.${pick(fancy ? ['x', 'y', 'z'] : ['x', 'y'])} ${pick(['=', '=', '+='])} ${expr('num')};`,
        () => { const a = mutable('arr'); return a.length ? `if (${a[0].name}.length < 20) ${a[0].name}.push(${expr('int')});` : `acc += ${expr('num')};`; },
        () => (p(0.25) ? `if (${expr('bool')}) return ${expr(pick(['num', 'int', 'str']))};` : note(expr('num'))),
      ];
      const rich = [
        () => { const c = numeric(); return `${v('arr')}.forEach((q) => { ${c} = num(${c}) + num(q); });`; },
        () => `switch (${expr('int')} & 3) { case 0: acc += 1; break; case 1: h ^= ${expr('int')}; case 2: acc -= ${expr('num')}; break; default: h++; }`,
        () => {
          if (inTry) return 'h++;';
          inTry = true;
          const body = block(1 + rng.int(2), p(0.4) ? `${pad}  if (${expr('bool')}) throw ${expr('num')};\n` : '');
          inTry = false;
          return `try ${body} catch (e) { h ^= num(e); }${p(0.3) ? ' finally { h += 3; }' : ''}`;
        },
        () => `for (const q of ${v('arr')}) { h = (h * 33 + num(q)) | 0; }`,
        () => { const c = numeric(); return `${c} = ${v('arr')}.reduce((a, q) => num(a) + num(q), 0);`; },
      ];
      return `${pad}${pick(fancy ? [...plain, ...rich, ...rich] : plain)()}\n`;
    }

    let body = '';
    for (let i = 0; i < 2; i++) {
      folds.push(`c${uid}`);
      body += `  let c${uid++} = ${lit('fold')};\n`;
    }
    for (const kind of ['arr', 'darr', 'obj', 'inst', 'ta', 'str', 'num', 'int']) {
      if (!p(0.4)) continue;
      const name = `v${uid++}`;
      body += `  let ${name} = ${local(kind)};\n`;
      scope.push({ name, kind });
    }
    while (budget > 0) body += stmt(1);
    const name = `f${idx}`;
    funcs.push({ name, params, weight, text: body });
    const result = pick(fancy ? ['acc + h', 'h', 'acc', 'num(acc) ^ h', '"" + acc + ":" + h'] : ['acc + h', 'h', 'acc']);
    return `function ${name}(out, n${params.map((q) => `, ${q.name}`).join('')}) {\n  let acc = ${pick(['0', '0.5', '1'])}, h = 7;\n${body}  return ${result};\n}\n`;
  }

  const defs = Array.from({ length: functions || 1 + rng.int(4) }, (_, i) => genFunction(i)).join('');
  const drive = [];
  for (const f of [...funcs].reverse()) {
    const warm = f.weight > 300 ? 12 : 60;
    const args = f.params.map((q) => [q, q].map((x) => `(${pick(HOT_WARM[x.kind])})`));
    const steady = args.map((_, j) => `A[${j}][i & ${p(0.8) ? 0 : 1}]`).join(', ');
    drive.push(`{ const A = [${args.map((a) => `[${a.join(', ')}]`).join(', ')}];\n  for (let i = 0; i < ${warm}; i++) go("${f.name}", () => ${f.name}(OUT, 0, ${steady}), i > ${warm - 3}); }`);
    for (let r = 0; r < 5; r++) {
      const j = rng.int(args.length);
      const other = args.map((a, i) => (i === j || r === 4 ? (f.params[i].kind === 'num' && p(0.3) ? 'NaN' : lit(p(0.8) ? f.params[i].kind : pick(HOT_KINDS))) : a[0]));
      drive.push(`go("${f.name}!", () => ${f.name}(OUT, 0, ${other.join(', ')}), true);`);
    }
    // Prefer a change to something this function uses.
    if (p(0.7)) drive.push(pick(f.text.includes('.sum(') ? HOT_CHANGES.slice(0, 1) : f.text.includes('.z') ? HOT_CHANGES.slice(1, 2) : HOT_CHANGES));
    drive.push(`for (let i = 0; i < ${warm >> 1}; i++) go("${f.name}'", () => ${f.name}(OUT, 0, ${args.map((a) => a[0]).join(', ')}), i === 3);`);
  }
  return { count: funcs.length, src: `"use strict";\n${defs}${HOT_SUFFIX}${drive.join('\n')}\nlog.push("sum=" + sum);\nconsole.log(log.join("\\n"));\n` };
}

// ---------- Oracle Execution ----------

function runCmd(cmd, args, env, timeoutMs) {
  const res = spawnSync(cmd, args, {
    env: { ...process.env, ...env },
    timeout: timeoutMs,
    encoding: 'utf8',
    maxBuffer: 2 * 1024 * 1024,
  });
  if (res.error && res.error.code === 'ETIMEDOUT') {
    return { status: 'timeout', stdout: '', stderr: 'timeout', code: -1, signal: null };
  }
  if (res.signal) {
    return { status: 'crash', stdout: res.stdout || '', stderr: res.stderr || '', code: -1, signal: res.signal };
  }
  if (res.status !== 0) {
    return { status: 'error', stdout: res.stdout || '', stderr: res.stderr || '', code: res.status, signal: null };
  }
  return { status: 'ok', stdout: (res.stdout || '').trim(), stderr: (res.stderr || '').trim(), code: 0, signal: null };
}

function runAotUbsan(jsPath, workDir, timeoutMs) {
  const binPath = join(workDir, 'prog_aot');
  const comp = runCmd(IBEX3C_BIN, ['--aot', '--ubsan', jsPath, '-o', binPath], {}, 20000);
  if (comp.status !== 'ok') {
    return { status: comp.status === 'crash' ? 'crash' : 'compile_error', stdout: '', stderr: comp.stderr, code: comp.code, signal: comp.signal };
  }
  return runCmd(binPath, [], { UBSAN_OPTIONS: 'print_stacktrace=1:halt_on_error=1' }, timeoutMs);
}

/** Everything a run may not change: output, exit code, fuel, and the message naming where it stopped. */
function runIbex(args, env, timeoutMs) {
  const res = runCmd(IBEX3_BIN, ['--no-lockdown', '--print-fuel', ...args], env, timeoutMs);
  const compiled = new Set();
  const message = [];
  let fuel = null;
  for (const line of res.stderr.split('\n')) {
    const done = /^\[ibex-jit\] compiled mod=0 fn#(\d+) /.exec(line);
    if (done) compiled.add(Number(done[1]));
    else if (line.startsWith('fuel_spent=')) fuel = Number(line.slice(11));
    else if (line && !line.startsWith('[ibex-jit]')) message.push(line);
  }
  const { status, code, signal } = res;
  return { status, code, signal, fuel, compiled, stdout: res.stdout.trim(), message: message.join('\n') };
}

const outOfMemory = (r) => /out of memory/i.test(r.message);

/** The first thing that differs between two runs, or null. */
function difference(a, b) {
  if (outOfMemory(a) || outOfMemory(b)) return null; // compiled code and collection move the limit
  if (b.status === 'crash' || b.status === 'timeout') return b.status;
  if (a.code !== b.code) return 'exit';
  if (a.stdout !== b.stdout || a.message !== b.message) return 'output';
  return a.fuel === b.fuel ? null : 'fuel';
}

const HOTNESS = ['2', '5', '5', '20'];
const GC = { IBEX_GC_STRESS: '1' };

/** Compare one compiled program with the interpreter in every JIT arm. */
function checkJit(ibcPath, src, seed, functions, base, gcBase, timeoutMs, stats, report) {
  const rng = new Rng(seed ^ 0x6a17);
  const jit = ['--jit-threshold', rng.pick(HOTNESS)];
  const check = (arm, expected, args, env = {}, allowed = () => false) => {
    const got = runIbex([...args, ibcPath], env, timeoutMs);
    stats.jitRuns++;
    const what = difference(expected, got);
    if (what && !allowed(got)) report(`jit_${what}`, { arm, args, env, expected, got });
    return got;
  };
  check('jit', base, jit);
  if (gcBase) check('jit gc', gcBase, jit, GC);
  if (!functions) return;
  for (let id = 1; id <= functions; id++) {
    const only = { IBEX_JIT_ONLY_FN: String(id), IBEX_JIT_TRACE: '1' };
    const got = check(`only fn#${id}`, base, jit, only);
    stats.functions++;
    if (got.compiled.has(id)) stats.functionsCompiled++;
    if (gcBase) check(`only fn#${id} gc`, gcBase, jit, { ...only, ...GC });
    // Run out somewhere in the middle. Both engines must stop at the same place.
    // @ref LLP 0037.000#231 — only the interpreter pauses inside a forEach callback. Compiled code
    // finishes the traversal first, within the nested allowance, so it may stop a little later.
    const budget = 1 + rng.int(Math.max(1, base.fuel));
    const cut = ['--fuel', String(budget)];
    const stopped = runIbex([...cut, ibcPath], {}, timeoutMs);
    const late = (r) => src.includes('.forEach(') && r.code === 3 && stopped.code === 3 && r.fuel >= stopped.fuel && r.fuel <= budget + 65536;
    check(`only fn#${id} ${cut.join(' ')}`, stopped, [...cut, ...jit], only, late);
  }
}

/** One hot program: node, interpreter, interpreter under GC stress, then the JIT arms. */
function checkHot(seed, ctx) {
  const { jsPath, ibcPath, timeoutMs, stats, report, hasJit } = ctx;
  const { src, count } = genHotProgram(seed);
  let expected;
  try {
    vm.runInNewContext(src, { console: { log: (x) => { expected = x; } } }, { timeout: 60 });
  } catch {
    stats.skipped++; // too slow for a run with every arm
    return null;
  }
  writeFileSync(jsPath, src);
  const comp = runCmd(IBEX3C_BIN, [jsPath, '-o', ibcPath], {}, timeoutMs);
  if (comp.status !== 'ok') return report('compile_fail', { comp }), src;
  const base = runIbex([ibcPath], {}, timeoutMs);
  if (outOfMemory(base)) return stats.skipped++, null;
  stats.ran++;
  if (base.status === 'crash' || base.status === 'timeout') return report(`interp_${base.status}`, { base }), src;
  if (base.stdout !== expected) report('v8_diverge', { nodeOut: expected, interpOut: base.stdout, message: base.message });
  const gc = runIbex([ibcPath], GC, timeoutMs * 2);
  const what = difference(base, gc);
  if (what) report(`gc_stress_${what}`, { base, gc });
  if (hasJit) checkJit(ibcPath, src, seed, count, base, what && what !== 'fuel' ? null : gc, timeoutMs * 2, stats, report);
  return src;
}

// ---------- Worker Loop ----------

if (!isMainThread) {
  const { workerId, startIter, endIter, baseSeed, aotEvery, timeoutMs, outDir, hasAotLib, hasJit, only, deadline } = workerData;
  const workDir = mkdtempSync(join(tmpdir(), `ibex3-fdiff-w${workerId}-`));
  const jsPath = join(workDir, 'prog.js');
  const ibcPath = join(workDir, 'prog.ibc');
  const stats = { ran: 0, skipped: 0, aotRan: 0, crashes: 0, gcDiverge: 0, aotDiverge: 0, v8Diverge: 0, jitRuns: 0, functions: 0, functionsCompiled: 0, findings: [] };

  try {
    for (let iter = startIter; iter < endIter; iter++) {
      const seed = (baseSeed ^ Math.imul(iter + 1, 2654435761)) >>> 0;
      if (Date.now() > deadline) break;
      const hot = only ? only === 'hot' : hasJit && iter % 2 === 1;
      let text = '';
      const report = (kind, detail) => {
        const f = { kind, seed, iter, hot, ...detail };
        stats.findings.push(f);
        writeFileSync(join(outDir, `${kind}_${seed}.js`), text);
        writeFileSync(join(outDir, `${kind}_${seed}.json`), JSON.stringify(f, (k, v) => (v instanceof Set ? [...v] : v), 2));
      };
      if (hot) {
        text = genHotProgram(seed).src;
        const ran = checkHot(seed, { jsPath, ibcPath, timeoutMs, stats, report, hasJit });
        if (ran && hasAotLib && aotEvery > 0 && (iter >> 1) % aotEvery === 0) {
          stats.aotRan++;
          // An executable takes seconds to build whatever its size, so give it many functions.
          text = genHotProgram(seed ^ 0xa07, 16).src;
          writeFileSync(jsPath, text);
          const native = join(workDir, 'hot_aot');
          if (runCmd(IBEX3C_BIN, [jsPath, '-o', ibcPath], {}, timeoutMs).status !== 'ok') { report('compile_fail', {}); continue; }
          // Two backends: the default goes through C, the other shares the JIT's compiler.
          const mode = seed & 32 ? '--aot' : '--aot=ssa';
          const comp = runCmd(IBEX3C_BIN, [mode, jsPath, '-o', native], {}, 60000);
          if (comp.status !== 'ok') { report('aot_compile_error', { comp }); continue; }
          const step = ['--step-fuel', String([1, 7, 100, 1009][seed & 3])];
          for (const [args, env] of [[[], {}], [step, {}], [[], GC]]) {
            const expected = runIbex([ibcPath], env, timeoutMs * 4);
            if (outOfMemory(expected)) break;
            const res = runCmd(native, ['--no-lockdown', '--print-fuel', ...args], env, timeoutMs * 4);
            const got = { ...res, stdout: res.stdout.trim(), fuel: Number(/^fuel_spent=(\d+)$/m.exec(res.stderr)?.[1]), message: res.stderr.replace(/^(fuel_spent|pauses)=\d+\n?/gm, '').trim() };
            const what = difference(expected, got);
            if (what) { stats.aotDiverge++; report(`aot_${what}`, { mode, args, env, expected, got }); }
          }
        }
        continue;
      }
      const src = generateProgram(seed);
      text = src;
      writeFileSync(jsPath, src);

      // 1. Node 24 oracle
      const nodeRes = runCmd(process.execPath, [jsPath], {}, timeoutMs);
      if (nodeRes.status !== 'ok') continue; // skip programs where V8 itself errored/timed out

      // Compile once to .ibc for Interp + GC_STRESS
      const compRes = runCmd(IBEX3C_BIN, [jsPath, '-o', ibcPath], {}, timeoutMs);
      if (compRes.status !== 'ok') {
        stats.crashes++;
        const f = { kind: 'compile_fail', seed, iter, compRes, src };
        stats.findings.push(f);
        writeFileSync(join(outDir, `compile_fail_${seed}.js`), src);
        writeFileSync(join(outDir, `compile_fail_${seed}.json`), JSON.stringify(f, null, 2));
        continue;
      }

      // 2. ibex3 Interp
      const interpRes = runCmd(IBEX3_BIN, [ibcPath], {}, timeoutMs);
      stats.ran++;

      if (interpRes.status === 'crash' || interpRes.status === 'timeout' || interpRes.status === 'error') {
        stats.crashes++;
        const f = { kind: `interp_${interpRes.status}`, seed, iter, nodeRes, interpRes };
        stats.findings.push(f);
        writeFileSync(join(outDir, `interp_${interpRes.status}_${seed}.js`), src);
        writeFileSync(join(outDir, `interp_${interpRes.status}_${seed}.json`), JSON.stringify(f, null, 2));
        continue;
      }

      // 3. ibex3 Interp + IBEX_GC_STRESS=1
      const gcRes = runCmd(IBEX3_BIN, [ibcPath], { IBEX_GC_STRESS: '1' }, timeoutMs * 2);
      if (gcRes.status !== 'ok' || gcRes.stdout !== interpRes.stdout) {
        stats.gcDiverge++;
        const f = { kind: `gc_stress_${gcRes.status}`, seed, iter, interpRes, gcRes };
        stats.findings.push(f);
        writeFileSync(join(outDir, `gc_stress_${seed}.js`), src);
        writeFileSync(join(outDir, `gc_stress_${seed}.json`), JSON.stringify(f, null, 2));
      }

      // Check V8 vs Interp
      if (interpRes.stdout !== nodeRes.stdout) {
        stats.v8Diverge++;
        const f = { kind: 'v8_diverge', seed, iter, nodeOut: nodeRes.stdout, interpOut: interpRes.stdout };
        stats.findings.push(f);
        writeFileSync(join(outDir, `v8_diverge_${seed}.js`), src);
        writeFileSync(join(outDir, `v8_diverge_${seed}.json`), JSON.stringify(f, null, 2));
      }

      if (hasJit) {
        const base = runIbex([ibcPath], {}, timeoutMs);
        const gcBase = runIbex([ibcPath], GC, timeoutMs * 2);
        checkJit(ibcPath, src, seed, 0, base, gcBase, timeoutMs * 2, stats, report);
      }

      // 4. ibex3 AOT + UBSan (sampled)
      if (hasAotLib && aotEvery > 0 && iter % aotEvery === 0) {
        stats.aotRan++;
        const aotRes = runAotUbsan(jsPath, workDir, timeoutMs);
        if (aotRes.status !== 'ok' || aotRes.stdout !== interpRes.stdout) {
          stats.aotDiverge++;
          const f = { kind: `aot_${aotRes.status}`, seed, iter, interpRes, aotRes };
          stats.findings.push(f);
          writeFileSync(join(outDir, `aot_${aotRes.status}_${seed}.js`), src);
          writeFileSync(join(outDir, `aot_${aotRes.status}_${seed}.json`), JSON.stringify(f, null, 2));
        }
      }
    }
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
  parentPort.postMessage(stats);
} else {
  const opts = parseArgs(process.argv);
  if (opts.print !== null) {
    process.stdout.write(genHotProgram(opts.print).src);
    process.exit(0);
  }
  if (!existsSync(IBEX3_BIN) || !existsSync(IBEX3C_BIN)) {
    console.error('Build release binaries first: cargo build --release --bin ibex3 --bin ibex3c');
    process.exit(2);
  }
  const hasAotLib = true;
  // Say so when the JIT is missing: a run without it must not look like a clean JIT run.
  const probe = spawnSync(IBEX3_BIN, ['--jit', '/dev/null'], { encoding: 'utf8' });
  const hasJit = opts.jit && !/requires building/.test(probe.stderr);
  if (opts.jit && !hasJit) {
    console.error('This ibex3 has no JIT. Build it with: cargo build --release -p ibex-cli --features jit (or pass --no-jit)');
    process.exit(2);
  }
  const deadline = Date.now() + opts.seconds * 1000;
  mkdirSync(opts.outDir, { recursive: true });

  console.log(`fuzz-diff: iters=${opts.iters} workers=${opts.workers} seed=${opts.seed} aotEvery=${opts.aotEvery} hasAotLib=${hasAotLib} jit=${hasJit} outDir=${opts.outDir}`);
  const t0 = Date.now();
  const chunk = Math.ceil(opts.iters / opts.workers);
  const agg = { findings: [] };

  const promises = [];
  for (let w = 0; w < opts.workers; w++) {
    const startIter = w * chunk;
    const endIter = Math.min(opts.iters, startIter + chunk);
    if (startIter >= endIter) break;
    promises.push(new Promise((res, rej) => {
      const worker = new Worker(new URL(import.meta.url), {
        workerData: {
          workerId: w,
          startIter,
          endIter,
          baseSeed: opts.seed,
          aotEvery: opts.aotEvery,
          timeoutMs: opts.timeoutMs,
          outDir: opts.outDir,
          hasAotLib,
          hasJit,
          only: opts.only,
          deadline,
          binDir: BIN_DIR,
        },
      });
      worker.on('message', (st) => {
        for (const [name, n] of Object.entries(st)) if (typeof n === 'number') agg[name] = (agg[name] ?? 0) + n;
        agg.findings.push(...st.findings);
        res();
      });
      worker.on('error', rej);
    }));
  }

  await Promise.all(promises);
  const dt = ((Date.now() - t0) / 1000).toFixed(1);
  console.log(`\n=== FUZZ-DIFF SUMMARY (${dt}s) ===`);
  console.log(Object.entries(agg).filter(([name]) => name !== 'findings').map(([name, n]) => `${name}=${n}`).join(' '));
  if (agg.findings.length > 0) {
    const byKind = new Map();
    for (const f of agg.findings) byKind.set(f.kind, (byKind.get(f.kind) || 0) + 1);
    console.log('Findings by kind:', Object.fromEntries(byKind));
    console.log(`Reproducers written to: ${opts.outDir}`);
    process.exit(1);
  }
}
