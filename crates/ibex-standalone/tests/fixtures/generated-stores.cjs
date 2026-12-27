// Run the store comparison again as text: in a function made from strings and in direct eval.
const fs = require("node:fs"), path = require("node:path"), assert = require("node:assert");
const source = fs.readFileSync(path.join(__dirname, "sloppy-stores.cjs"), "utf8"), lines = [];
const print = {log: text => lines.push(text)};
new Function("require", "console", source)(require, print);
{ const run = eval("(function (require, console) {" + source + "\n})"); run(require, print); }
assert.deepEqual(lines, ["ok", "ok"]);
// The caches are shared by strict and non-strict stores. A store that fills one must not decide for the other.
const loose = new Function("o", "k", "v", "o[k] = v; o.a = v;"), strict = new Function("o", "k", "v", "'use strict'; o[k] = v; o.a = v;");
for (const first of [loose, strict]) {
  const open = {a: 0, b: 0}, shut = Object.freeze({a: 0, b: 0});
  for (let i = 1; i < 100; i++) { first(open, "b", i); loose(open, "b", i); loose(shut, "b", i); assert.throws(() => strict(shut, "b", i), TypeError); }
  assert.deepEqual([open, shut], [{a: 99, b: 99}, {a: 0, b: 0}]);
}
// A setter added to the prototype later must run, and a read-only property there must block the store.
{ const Point = new Function("return function Point(x) { this.x = x; this.y = 1; }")();
  let p; for (let i = 0; i < 300; i++) p = new Point(i);
  assert.deepEqual({...p}, {x: 299, y: 1});
  Object.defineProperty(Point.prototype, "x", {set(v) { this.w = v; }, configurable: true});
  assert.deepEqual({...new Point(5)}, {w: 5, y: 1});
  Object.defineProperty(Point.prototype, "x", {value: 0, writable: false});
  assert.deepEqual({...new Point(5)}, {y: 1}); }
console.log("ok");
