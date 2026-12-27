// Object.values, Object.entries and Object.assign ask for each key when its turn comes,
// after the getters before it have run. Spread takes another way, so compare with that.
import assert from "node:assert/strict";
const uses = {
  values: [Object.values, o => Object.keys(o).map(k => o[k])],
  entries: [Object.entries, o => Object.keys(o).map(k => [k, o[k]])],
  assign: [o => Object.assign({}, o), o => o],
};
const define = (o, k, d) => Object.defineProperty(o, k, {configurable:true, ...d});
const named = {
  show: o => define(o, "b", {enumerable:true}), hide: o => define(o, "b", {enumerable:false}), drop: o => { delete o.b; },
  all: o => { delete o.b; delete o.c; delete o.d; }, add: o => { o.z = 26; }, change: o => { o.b = {v:"new"}; o.c = 9; },
  getter: o => define(o, "b", {get() { return "got"; }, enumerable:true}), again: o => { delete o.b; o.b = "again"; },
  many: o => { for (let i = 0; i < 40; i++) o["k" + i] = {i}; delete o.c; },
};
const bases = [() => ({}), () => [], () => [10,11,12], () => function () {}, () => new Map(), () => new Date(0), () => new Uint8Array(2),
  () => new String("xy"), () => new Error("m"), () => Object.create(null), () => (function () { return arguments; })(1,2), () => new (class K {})()];
function same(make) {
  for (const [name, [use, want]] of Object.entries(uses)) assert.deepEqual(use(make()), want({...make()}), name);
}
for (const base of bases) for (const act of Object.values(named)) for (const enumerable of [true,false]) same(() => {
  const o = base(); let first = true;
  define(o, "a", {enumerable:true, get() { if (first) { first = false; act(o); } return 1; }});
  define(o, "b", {enumerable, writable:true, value:{v:2}}); o.c = 3; o.d = "four";
  return o;
});
const elements = [a => { a.length = 1; }, a => { delete a[2]; }, a => define(a, 2, {enumerable:false}), a => { a[2] = "new"; a[3] = {x:1}; },
  a => { for (let i = 4; i < 60; i++) a[i] = i; }, a => Object.freeze(a), a => { a.name = "n"; }];
for (const act of elements) for (const at of [0,1]) same(() => {
  const a = [1,2,3,4]; let first = true;
  return define(a, at, {enumerable:true, get() { if (first) { first = false; act(a); } return "g"; }});
});
assert.deepEqual(Object.entries(define([1,2,3], 0, {enumerable:true, get() { return 0; }})), [["0",0],["1",2],["2",3]]);
console.log("ok");
