// Model of replicas merging the same three records, for one or two keys, in every order. All orders
// must end with the same log. Values are small integers: `f32` sums of arbitrary values can still
// round differently in different orders.
import {
  asBytes, fail, readU32LE, requires, u32, writeF32LE, writeU16LE, writeU32LE, type InOut, type Ranged,
  type ViewBundle, type i32,
} from "@ibex/prelude";
import { mergeCrdtLogs } from "./binary-crdt-merge.ibx.ts";

type State = ViewBundle<{
  readonly records: InOut<Uint8Array>; // three 16-byte records
  readonly received: InOut<Uint8Array>;
  readonly merged: InOut<Uint8Array>;
  readonly size: InOut<Int32Array>; // bytes used in `merged`
}>;

function writeRecord(out: InOut<Uint8Array>, node: i32, key: i32, op: i32, time: i32): void {
  const at: i32 = node * 16;
  writeU32LE(out, at, u32(key));
  writeU32LE(out, at + 4, u32(time));
  writeU16LE(out, at + 8, node);
  out[at + 10] = op;
  if (op === 2) out[at + 11] = 1; // deletes carry a flag and no value
  else writeF32LE(out, at + 12, node === 0 ? 1.0 : node === 1 ? 2.0 : 4.0);
}

// `split` picks which record, if any, has a key of its own.
export function modelInit(
  s: State, op0: Ranged<i32, 1, 3>, op1: Ranged<i32, 1, 3>, op2: Ranged<i32, 1, 3>,
  time0: Ranged<i32, 1, 3>, time1: Ranged<i32, 1, 3>, time2: Ranged<i32, 1, 3>, split: Ranged<i32, 0, 3>,
): void {
  requires(s.records.length === 48 && s.received.length === 3 && s.merged.length === 32 && s.size.length === 1);
  writeRecord(s.records, 0, split === 0 ? 8 : 9, op0, time0);
  writeRecord(s.records, 1, split === 1 ? 8 : 9, op1, time1);
  writeRecord(s.records, 2, split === 2 ? 10 : 9, op2, time2);
}

export function actionReceive(s: State, node: Ranged<i32, 0, 2>): boolean {
  if (s.received[node] !== 0) return false;
  const next = new Uint8Array(16);
  const before = new Uint8Array(32);
  const after = new Uint8Array(48);
  for (let i: i32 = 0; i < 16; i++) next[i] = s.records[node * 16 + i];
  for (let i: i32 = 0; i < 32; i++) before[i] = s.merged[i];
  const size: i32 = s.size[0];
  if (size < 0 || size > 32) return false;
  const count: i32 = mergeCrdtLogs(asBytes(before).subarray(0, size), asBytes(next), after);
  if (count < 1 || count > 2) fail(1, "two keys merged into more than two records");
  for (let i: i32 = 0; i < 32; i++) s.merged[i] = after[i];
  s.size[0] = count * 16;
  s.received[node] = 1;
  return true;
}

export function alwaysSortedByKey(s: State): boolean {
  return s.size[0] !== 32 || readU32LE(asBytes(s.merged), 0) < readU32LE(asBytes(s.merged), 16);
}

export function alwaysAgreesWithNodeOrder(s: State): boolean {
  if (s.received[0] === 0 || s.received[1] === 0 || s.received[2] === 0) return true;
  const a = new Uint8Array(16);
  const b = new Uint8Array(16);
  const c = new Uint8Array(16);
  const ab = new Uint8Array(32);
  const abc = new Uint8Array(48);
  for (let i: i32 = 0; i < 16; i++) {
    a[i] = s.records[i];
    b[i] = s.records[16 + i];
    c[i] = s.records[32 + i];
  }
  const first: i32 = mergeCrdtLogs(asBytes(a), asBytes(b), ab);
  if (first < 1 || first > 2) return false;
  // Merge the other way round, so both arguments are longer than one record at some point.
  const count: i32 = mergeCrdtLogs(asBytes(c), asBytes(ab).subarray(0, first * 16), abc);
  if (count * 16 !== s.size[0]) return false;
  for (let i: i32 = 0; i < 32; i++) {
    if (s.merged[i] !== abc[i]) return false;
  }
  return true;
}
