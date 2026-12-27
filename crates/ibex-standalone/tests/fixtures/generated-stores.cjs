// Run the store comparison again as text: in Function, both kinds of eval and vm scripts.
const fs = require("node:fs"), path = require("node:path"), assert = require("node:assert"), vm = require("node:vm");
const source = fs.readFileSync(path.join(__dirname, "sloppy-stores.cjs"), "utf8"), lines = [];
const print = {log: text => lines.push(text)};
new Function("require", "console", source)(require, print);
{ const run = eval("(function (require, console) {" + source + "\n})"); run(require, print); }
const wrapped = "(function (require, console) {" + source + "\n})";
(0, eval)(wrapped)(require, print);
new vm.Script(wrapped).runInThisContext()(require, print);
vm.compileFunction(source, ["require", "console"])(require, print);
assert.deepEqual(lines, ["ok", "ok", "ok", "ok", "ok"]);
// The same rules hold in another realm, at the top level of a script and in code that it makes.
{ const stores = `var frozen = Object.freeze({a: 1}), seen = [], getter = {get g() { return 1; }};
    var attempt = function (f) { try { f(); seen.push("ok"); } catch (e) { seen.push(e.name); } };
    frozen.a = 2; "abc".length = 1; getter.g = 2; seen.push(frozen.a + getter.g);
    attempt(function () { frozen.a = 2; }); attempt(() => { frozen["b"] = 2; }); attempt(function () { "use strict"; frozen.a = 2; });
    attempt(() => { class A { static { frozen.a = 2; } } }); attempt(() => { new (class { constructor() { frozen.a = 2; } }); });
    attempt(new Function("frozen.a = 2")); attempt(() => { (0, eval)("frozen.a = 2"); }); attempt(() => { (0, eval)("'use strict'; frozen.a = 2"); });
    attempt(function* () { frozen.a = 2; }().next.bind(function* () { frozen.a = 2; }()));
    seen.join()`, want = "2,ok,ok,TypeError,TypeError,TypeError,ok,ok,TypeError,ok";
  assert.equal(vm.runInNewContext(stores), want); assert.equal(vm.runInThisContext(stores), want);
  assert.throws(() => vm.runInNewContext("'use strict'; Object.freeze({a: 1}).a = 2"), {name: "TypeError"}); }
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
