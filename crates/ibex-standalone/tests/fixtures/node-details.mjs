// Small things in which Ibex differed from Node.
import assert from "node:assert/strict";
import fs from "node:fs";
import zlib from "node:zlib";
// A search for UTF-16 text ignores an odd last byte, also when it counts from the end.
for (const enc of ["utf16le","ucs2"]) {
  const find = (n, at, text = "") => [Buffer.alloc(n).indexOf(text,at,enc), Buffer.alloc(n).lastIndexOf(text,at,enc)];
  assert.deepEqual([find(1), find(1,1), find(3), find(3,9), find(3,-1), find(5,9), find(5,-1)], [[0,0],[0,0],[0,2],[2,2],[1,1],[4,4],[3,3]]);
  const b = Buffer.from([1,0,2,0,1,0,9]);
  assert.deepEqual([b.indexOf("\x01",-2,enc), b.indexOf("\x01",-1,enc), b.lastIndexOf("\x01",undefined,enc), b.lastIndexOf("\x01",-3,enc), b.indexOf("\x01\x02",-7,enc)],
    [4,-1,4,0,0]);
}
assert.equal(Buffer.alloc(3).lastIndexOf("",undefined,"latin1"), 3);
const line = C => { const l = []; for (let p = Object.getPrototypeOf(C); p.name !== "Transform"; p = Object.getPrototypeOf(p)) l.push(p.name); return l.join(); };
assert.deepEqual(["Gzip","Unzip","BrotliCompress","ZstdDecompress"].map(k => line(zlib[k])), ["Zlib,ZlibBase","Zlib,ZlibBase","Brotli,Zlib,ZlibBase","Zstd,ZlibBase"]);
assert.deepEqual(["Gzip","BrotliCompress","ZstdCompress"].map(k => typeof zlib[k].prototype.params), ["function","function","undefined"]);
// A path is not taken for the callback that is missing.
for (const name of ["stat","readFile","readdir","unlink","mkdir"])
  assert.throws(() => fs[name]("/x"), {code:"ERR_INVALID_ARG_TYPE", message:'The "cb" argument must be of type function. Received undefined'});
// The callback of a write to stdout or stderr comes later, before promises of the same turn.
const order = [];
for (const s of [process.stdout, process.stderr]) { s.write("", err => order.push(err)); s.write("","utf8",() => order.push("done")); }
order.push("after");
process.nextTick(() => order.push("tick"));
await new Promise(setImmediate);
assert.deepEqual(order, ["after",null,"done",null,"done","tick"]);
console.log("ok");
