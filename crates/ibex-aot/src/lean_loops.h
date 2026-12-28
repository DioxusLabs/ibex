/* Part of `lean.h`: lists in the loops of `lean_loops.rs`.
 *
 * @ref LLP 0024#2411-loops-over-plain-numbers — how long a loop may use what it knows of a list */

/* What a loop knows of a list. The type is LT_ASK until the loop needs it and after anything that can change it, or
 * LT_LATER after a call. Then only what reads the list looks at it: to learn what a write may do takes longer than one
 * write without knowing it. The elements of the types from LT_VIEW on are numbers in memory, in the order of the kinds
 * of a typed array. */
enum { LT_LATER, LT_ASK, LT_NONE, LT_VALUES, LT_TEXT, LT_WIDE, LT_ARRAY, LT_VIEW = 8, LT_BYTES = LT_VIEW, LT_WORDS = LT_VIEW + 5, LT_DOUBLES = LT_VIEW + 8 };
/* Whether an element takes any value in place, and which builtin methods the list has. With LT_LAZY the next write
 * asks for that. LT_HELD is a typed array whose place holds as long as its header does, with its kind above. */
enum { LT_LAZY = 1, LT_OPEN = 2, LT_PUSH = 4, LT_POP = 8, LT_CODES = 16, LT_HELD = 32, LT_KIND = 8 };
typedef struct { uint8_t *at; uint32_t n; uint16_t type, may; } LList;
/* Views can share their memory, but no other data is there. */
typedef struct { uint8_t v; } LByte;
typedef struct { uint16_t v; } __attribute__((may_alias)) LHalf;
typedef struct { uint32_t v; } __attribute__((may_alias)) LWord;
typedef struct { float v; } __attribute__((may_alias)) LFloat;
/* What the array `o` of `n` elements in `st` lets the loop do. `want` tells whether that reads the length, with LT_OPEN,
 * and which of the methods it calls. */
LN_IN uint32_t ln_rights(VmState *vm, uint8_t *cage, uint32_t o, uint64_t h, uint32_t st, uint32_t want) {
    uint32_t kind = (uint16_t)(h >> 16), may = LT_OPEN;
    if ((h & 0xff00u & ~(uint64_t)FLAG_REMEMBERED) || (kind != 0 && !ln_young(vm, st) && !(LH(st) & FLAG_REMEMBERED))) return 0;
    if (kind == 2u || LF(st + OFF_SVA_LEN) != (uint32_t)(h >> 32) || LH(st) >> 32 >= 1u << 28) return may;
    if ((want & LT_PUSH) && LN_STANDARD(o, LQ_push)) may |= LT_PUSH;
    if ((want & LT_POP) && LN_STANDARD(o, LQ_pop)) may |= LT_POP;
    return may;
}
LN_LEAF uint32_t ln_may(uint32_t o, uint32_t want) { LN_VM; return ln_rights(vm, cage, o, LH(o), LF(o + OFF_ARR_STORAGE), want); }
LN_LEAF_STORE LList ln_list(uint32_t o, uint32_t want) {
    LN_VM;
    LList l = { NULL, 0, LT_NONE, 0 };
    if (UNLIKELY(TAG(o) != 0)) {
        const uint8_t *data;
        uint32_t units, bytes, meta;
        if (TAG(o) == STAG_STRING && str_raw_view(vm, cage, cage + (o - STAG_STRING), (meta = (uint32_t)LH(o - STAG_STRING)), &data, &units, &bytes)) l = (LList){ (uint8_t *)data, units, meta & FLAG_TWO_BYTE ? LT_WIDE : LT_TEXT, ln_std[LQ_charCodeAt] != 1u ? LT_CODES : 0 };
        return l;
    }
    uint64_t h = LH(o);
    uint32_t n = (uint32_t)(h >> 32), kind = (uint16_t)(h >> 16);
    if (n > INT32_MAX) return l;
    if ((uint8_t)h == CELL_ARRAY) {
        uint32_t st = LF(o + OFF_ARR_STORAGE);
        l.n = n; l.type = LT_ARRAY;
        if (st == 0 || kind > 2u || LF(st + OFF_SVA_LEN) < n) return l;
        l.at = cage + st + OFF_SVA_SLOTS; l.type = kind == 0 ? LT_DOUBLES : LT_VALUES;
        l.may = ln_rights(vm, cage, o, h, st, want);
    } else if ((uint8_t)h == CELL_TYPED_ARRAY && kind <= 8u && !((want & LT_OPEN) && LF(o + OFF_TA_PROPS) != 0)) {
        uint8_t *p = n != 0 ? ln_view(vm, o, h, 0, &kind, 1) : NULL;
        if (n == 0 || p != NULL) l = (LList){ p, n, LT_VIEW + kind, LT_OPEN | LT_HELD | kind << LT_KIND };
    }
    return l;
}
#define LN_ASK(w, o, want) { LList l = ln_list(o, want); p##w = l.at; n##w = l.n; t##w = l.type; f##w = l.may; if (t##w <= LT_ASK) __builtin_unreachable(); }
/* Inline typed-array entry check for hoisted loop-invariant views; falls back to `ln_list` otherwise. */
LN_IN void ln_ask_view(VmState *vm, uint8_t *cage, uint32_t o, uint32_t want, uint8_t **pp, uint32_t *pn, uint32_t *pt, uint32_t *pf) {
    uint64_t h; uint32_t n, kind; uint8_t *p = NULL;
    if (LIKELY(TAG(o) == 0) && LIKELY((uint8_t)(h = LH(o)) == CELL_TYPED_ARRAY)
        && LIKELY((n = (uint32_t)(h >> 32)) <= INT32_MAX) && LIKELY((kind = (uint16_t)(h >> 16)) <= 8u)
        && LIKELY(!((want & LT_OPEN) && LF(o + OFF_TA_PROPS) != 0))
        && (n == 0 || LIKELY((p = ln_view(vm, o, h, 0, &kind, 1)) != NULL))) {
        *pp = p; *pn = n; *pt = LT_VIEW + kind; *pf = LT_OPEN | LT_HELD | (kind << LT_KIND);
        return;
    }
    LList l = ln_list(o, want);
    *pp = l.at; *pn = l.n; *pt = l.type; *pf = l.may;
    if (*pt <= LT_ASK) __builtin_unreachable();
}
#define LN_ASK_VIEW(w, o, want) ln_ask_view(vm, cage, (o), (want), &p##w, &n##w, &t##w, &f##w)
/* The same for what reads a list, without a call when that is an array of values, which can have holes, or a short text.
 * The sum brings the first bit of both kinds of elements to the same place. */
#define LN_LOOK_TEXT(w, o, want) { \
    if (LIKELY(TAG(o) == STAG_STRING) && LIKELY((LH(o - STAG_STRING) & (0xffu | FLAG_TWO_BYTE)) == CELL_STRING_INLINE) && LIKELY(ln_std[LQ_charCodeAt] != 1u)) { \
        p##w = cage + (o - STAG_STRING) + OFF_STR_INLINE_DATA; n##w = (uint32_t)(LH(o - STAG_STRING) >> 32); t##w = LT_TEXT; f##w = LT_CODES; \
    } else LN_ASK(w, o, want) }
#define LN_LOOK(w, o, want) { uint32_t s; \
    if (LIKELY(TAG(o) == 0) && LIKELY((((uint32_t)LH(o) + (1u << 16)) & 0xfffe00ffu) == (CELL_ARRAY | (2u << 16))) && LIKELY((s = LF(o + OFF_ARR_STORAGE)) != 0) && LIKELY((n##w = (uint32_t)(LH(o) >> 32)) <= LF(s + OFF_SVA_LEN))) { \
        p##w = cage + s + OFF_SVA_SLOTS; f##w = t##w; t##w = LT_VALUES; \
    } else LN_LOOK_TEXT(w, o, want) }
/* Is the typed array in `o` still what the last look found? */
#define LN_HELD(w, o, want) (t##w == LT_LATER && (f##w & LT_HELD) && LH(o) == ((uint64_t)n##w << 32 | (f##w >> LT_KIND) << 16 | CELL_TYPED_ARRAY) && (!((want) & LT_OPEN) || LF(o + OFF_TA_PROPS) == 0))
/* The same for a read of a number, which is most likely in a typed array. */
#define LN_LOOK_VIEW(w, o, want) { if (LIKELY(LN_HELD(w, o, want))) t##w = LT_VIEW + (f##w >> LT_KIND); else LN_LOOK(w, o, want) }
/* The same for what is most likely a typed array of a known kind. */
#define LN_LOOK_AGAIN(w, o, want) { if (LIKELY(LN_HELD(w, o, want))) t##w = LT_VIEW + (f##w >> LT_KIND); else LN_ASK(w, o, want) }
/* The same for a write. */
#define LN_LOOK_OPEN(w, o, want) { if (LIKELY(LN_HELD(w, o, want))) t##w = LT_VIEW + (f##w >> LT_KIND); else if (t##w == LT_ASK) LN_ASK(w, o, want) }
/* Inline packed-array check for push loops after a call (avoids falling to `ln_list` or `ln_push_one`). */
#define LN_LOOK_PUSH(w, o, want) { uint32_t _s; uint64_t _h; \
    if (LIKELY(TAG(o) == 0) && LIKELY(((_h = LH(o)) & (UINT64_C(0xf8000000ffff00ff) | (0xff00u & ~(uint64_t)FLAG_REMEMBERED))) == (CELL_ARRAY | (1u << 16))) \
        && LIKELY(LN_STANDARD(o, LQ_push)) && LIKELY((_s = LF(o + OFF_ARR_STORAGE)) != 0) \
        && LIKELY(ln_young(vm, _s) || (LH(_s) & FLAG_REMEMBERED)) && LIKELY(LF(_s + OFF_SVA_LEN) == (uint32_t)(_h >> 32)) \
        && LIKELY(LH(_s) >> 32 < (1u << 28))) { \
        p##w = cage + _s + OFF_SVA_SLOTS; n##w = (uint32_t)(_h >> 32); t##w = LT_VALUES; \
        f##w = LT_OPEN | LT_PUSH | (((want) & LT_POP) && LN_STANDARD(o, LQ_pop) ? LT_POP : 0u); \
    } else if (t##w == LT_ASK) LN_ASK(w, o, want) }
/* Element `i` of the compact values, the units and the numbers at `p`. */
#define LN_ITEM(p, i) (((LField *)(p))[i].v)

/* @ref LLP 0004#captured-string-appends — the compact site must still name an own data slot. */
LN_NI uint32_t ln_append(uint32_t recv, const LSite *site, uint32_t list, int64_t cursor,
    uint32_t skip, uint32_t sink, uint32_t upval, IbexAotFn entry) {
    LN_VM;
    if ((uint64_t)cursor > INT32_MAX || TAG(list) != 0 || !ln_kind(cage, recv, CELL_OBJECT)
        || !ln_knows(cage, recv, site) || (int32_t)site->off <= 0) return 0;
    uint32_t method = ln_slot(LN_CELL(recv), site->off);
    if (TAG(method) != 0) return 0;
    uint32_t n = ibex_aot_append_cells(vm, cage, list, (uint32_t)cursor, skip,
        vm->fuel_budget_left, method, sink, upval, entry);
    vm->fuel_budget_left -= 2u * n;
    return n;
}
#define LN_ITEM64(p, i) (((LWide *)(p))[i].v)
#define LN_WORD(p, i, type) ((type) == LT_WORDS ? (int64_t)(int32_t)((LWord *)(p))[i].v : (int64_t)((LWord *)(p))[i].v)
/* The integer that `d` is, or INT64_MIN. */
LN_IN int64_t ln_integer(double d) {
    int64_t n = d > -9007199254740992.0 && d < 9007199254740992.0 ? (int64_t)d : INT64_MIN;
    return (double)n == d && (n != 0 || f64_to_u64(d) == 0) ? n : INT64_MIN;
}
LN_IN int64_t ln_integer_of(const uint8_t *cage, uint32_t v) {
    double d;
    return TAG(v) == STAG_SMI ? (int32_t)v >> 3 : ln_f64(cage, v, &d) ? ln_integer(d) : INT64_MIN;
}
LN_LEAF int64_t ln_wide_integer(const uint8_t *cage, uint32_t v) { return ln_integer_of(cage, v); }
/* Element `i` of a list of `n` as a number, or ETAG_EMPTY. */
LN_LEAF uint64_t ln_item_number(const uint8_t *cage, const uint8_t *p, uint32_t n, uint32_t type, uint64_t i) {
    static const uint8_t shifts[] = { 0, 0, 0, 1, 1, 2, 2, 2, 3 };
    double d;
    if (i >= n) return ETAG_EMPTY;
    if (type >= LT_VIEW) return f64_to_u64(ln_view_double(p + (i << shifts[type - LT_VIEW]), type - LT_VIEW));
    return type == LT_VALUES && ln_f64(cage, LN_ITEM(p, i), &d) ? f64_to_u64(d) : ETAG_EMPTY;
}
/* The same as an integer, or INT64_MIN. */
LN_LEAF int64_t ln_item_integer(const uint8_t *cage, const uint8_t *p, uint32_t n, uint32_t type, uint64_t i) {
    static const uint8_t shifts[] = { 0, 0, 0, 1, 1, 2, 2 };
    if (i >= n) return INT64_MIN;
    if (type >= LT_VIEW + 7) return ln_integer(ln_view_double(p + (i << (type - (LT_VIEW + 5))), type - LT_VIEW));
    if (type >= LT_VIEW) return ln_view_int(p + (i << shifts[type - LT_VIEW]), type - LT_VIEW);
    return type == LT_VALUES ? ln_integer_of(cage, LN_ITEM(p, i)) : INT64_MIN;
}
/* The same as any value, or SV_EMPTY. */
LN_LEAF_STORE uint32_t ln_item_value(const uint8_t *p, uint32_t n, uint32_t type, uint64_t i) {
    LN_VM;
    if (i >= n) return SV_EMPTY;
    if (type == LT_DOUBLES) return ln_small(vm, u64_to_f64(LN_ITEM64(p, i)));
    if (type == LT_VALUES) return LN_ITEM(p, i);
    if (type == LT_TEXT) return ln_unit_text(vm, p[i]);
    if (type == LT_BYTES) return SMI(p[i]);
    uint64_t w = type >= LT_VIEW ? ln_item_number(cage, p, n, type, i) : ETAG_EMPTY;
    return w < FIRST_TAG_BITS ? ln_small(vm, u64_to_f64(w)) : SV_EMPTY;
}
/* Cold batch boxer for loop exits: stores into `out[0..n-1]` (rooted in `S`) and returns 0 on error, 1 without GC, 2 if `ln_box` ran. */
LN_COLD uint32_t ln_box_many(LRoot *out, const double *vals, uint32_t n) {
    LN_VM;
    uint32_t rc = 1u;
    for (uint32_t i = 0; i < n; i++) out[i].v = SV_UNDEFINED;
    for (uint32_t i = 0; i < n; i++) {
        uint32_t v = ln_small(vm, vals[i]);
        if (UNLIKELY(v == SV_EMPTY)) {
            rc = 2u;
            v = ln_box(out + n, vals[i]);
            if (UNLIKELY(v == SV_EMPTY)) return 0u;
        }
        out[i].v = v;
    }
    return rc;
}
/* Fast Math.min/Math.max for 2 BoxedDouble/mixed numeric args with zero allocation. */
LN_LEAF uint32_t ln_math_minmax_f64(uint32_t max, uint32_t a0, uint32_t a1) {
    LN_VM;
    double p, q;
    if (!ln_f64(cage, a0, &p) || !ln_f64(cage, a1, &q)) return SV_EMPTY;
    if (p != p) return a0;
    if (q != q) return a1;
    if (p == q) return (max ? f64_to_u64(p) < f64_to_u64(q) : f64_to_u64(p) > f64_to_u64(q)) ? a0 : a1;
    return (max ? p > q : p < q) ? a0 : a1;
}
/* Append `argc` numeric arguments to a `CELL_DOUBLE_ARRAY` (or convert a small fresh `CELL_SV_ARRAY` on BoxedDouble). */
LN_LEAF_STORE uint32_t ln_push_doubles(uint32_t o, uint64_t h, uint32_t st, uint32_t n, const uint32_t *args, uint32_t argc) {
    LN_VM;
    uint32_t kind = (uint16_t)(h >> 16);
    if (kind == 0u && LIKELY((uint8_t)LH(st) == CELL_DOUBLE_ARRAY) && LIKELY(n + argc < (1u << 28) - 256u)) {
        double ds[8];
        if (LIKELY(argc <= 8u)) {
            uint32_t j = 0;
            for (; j < argc && LIKELY(ln_f64(cage, args[j], &ds[j])); j++) {}
            if (LIKELY(j == argc)) {
                if (UNLIKELY(n + argc > LH(st) >> 32)) {
                    uint32_t cap = n < 4u ? 8u : n * 2u;
                    if (n + argc > cap || (st = ln_roomier(vm, o, st, n, 8u, CELL_DOUBLE_ARRAY)) == 0) return SV_EMPTY;
                }
                for (j = 0; j < argc; j++) LW(st + 16u + (n + j) * 8u) = f64_to_u64(ds[j]);
                LF(st + OFF_SVA_LEN) = n + argc;
                LH(o) = h + ((uint64_t)argc << 32);
                return SMI(n + argc);
            }
        }
    } else if (kind == 1u && n == 0u && argc <= 4u && argc <= (LH(st) >> 33) && ln_young(vm, st)) {
        double ds[4];
        uint32_t j = 0;
        for (; j < argc && LIKELY(ln_f64(cage, args[j], &ds[j])); j++) {}
        if (LIKELY(j == argc)) {
            for (j = 0; j < argc; j++) LW(st + 16u + j * 8u) = f64_to_u64(ds[j]);
            LW(st) = CELL_DOUBLE_ARRAY | (LH(st) >> 33 << 32);
            LF(st + OFF_SVA_LEN) = argc;
            LH(o) = CELL_ARRAY | (h & 0xff00u) | ((uint64_t)argc << 32);
            return SMI(argc);
        }
    }
    return SV_EMPTY;
}
/* Append to the array `o` with the `n` elements at `p`, when it has room for one more. */
LN_IN int ln_item_next(uint8_t *cage, uint32_t o, uint8_t *p, uint32_t n) {
    if (UNLIKELY(n >= (uint32_t)(((LHead *)(p - OFF_SVA_SLOTS))->v >> 32))) return 0;
    LN_ITEM(p - OFF_SVA_SLOTS + OFF_SVA_LEN, 0) = n + 1u;
    LH(o) = (uint32_t)LH(o) | ((uint64_t)(n + 1u) << 32);
    return 1;
}
/* Append two elements to the array `o` with `n` elements at `p`, when it has room for both. */
LN_IN int ln_item_next2(uint8_t *cage, uint32_t o, uint8_t *p, uint32_t n) {
    if (UNLIKELY(n + 2u > (uint32_t)(((LHead *)(p - OFF_SVA_SLOTS))->v >> 32))) return 0;
    LN_ITEM(p - OFF_SVA_SLOTS + OFF_SVA_LEN, 0) = n + 2u;
    LH(o) = (uint32_t)LH(o) | ((uint64_t)(n + 2u) << 32);
    return 1;
}
/* Strict equality where either operand may be lazily unboxed (`v == SV_EMPTY` -> value is in `d`). */
LN_IN uint32_t ln_seq_num(VmState *vm, uint32_t a, double da, uint32_t b, double db) {
    const uint8_t *cage = LN_CAGE;
    if (a == SV_EMPTY && b == SV_EMPTY) return da == db;
    if (LIKELY(a != SV_EMPTY && b != SV_EMPTY)) return ln_seq(vm, a, b);
    double p, q;
    return ln_number(cage, a, da, &p) && ln_number(cage, b, db, &q) && p == q;
}
/* Take the last of its `n` elements away. */
LN_IN void ln_item_last(uint8_t *cage, uint32_t o, uint8_t *p, uint32_t n) {
    LN_ITEM(p - OFF_SVA_SLOTS + OFF_SVA_LEN, 0) = n - 1u;
    LH(o) = (uint32_t)LH(o) | ((uint64_t)(n - 1u) << 32);
}
#define LN_FITS(x) (sizeof(x) == 4 ? (uint32_t)(x) + (1u << 28) < (1u << 29) : (uint64_t)(x) + (1u << 28) < (1u << 29))
/* A copy of a loop waits longer each time that it gives up at once, `far` being the rounds that it has done. */
typedef struct { uint32_t wait, last; } LTry;
LN_LEAF_STORE void ln_gave_up(LTry *t, uint32_t far) { t->last = LN_STRESS || far >= 4u ? 0 : t->last >= 512u ? 1024u : t->last * 2u + 1u; t->wait = t->last; }

extern int ibex_try_resolve_child_fast(VmState *vm, uint8_t *cage, uint32_t p_off, uint64_t val);
extern int ibex_try_adopt_promise_fast(VmState *vm, uint8_t *cage, uint32_t inner, uint32_t child);
LN_NI uint32_t ln_call_any(LRoot *top, uint32_t cv, uint32_t tv, uint32_t a0, uint32_t a1, uint32_t a2, uint32_t argc);
LN_NI uint32_t ln_direct(LRoot *top, uint32_t cv, uint32_t tv, uint32_t a0, uint32_t a1, uint32_t a2, uint32_t argc);
LN_NI uint32_t ln_resolve_direct(LRoot *top, uint32_t cv, uint32_t tv, uint32_t a0, uint32_t a1, uint32_t a2, uint32_t argc) {
    LN_VM;
    uint32_t p_off = LF(cv + OFF_NF_BOUND_CAP);
    uint64_t w[1] = { argc != 0 ? UNP(a0) : ETAG_UNDEFINED }, r;
    if (LIKELY(p_off != 0u) && LIKELY(ibex_try_bound_promise_resolve_fast(vm, cage, p_off, w, argc, &r) == 2)) {
        vm->record_box_floor = 0; return SV_UNDEFINED;
    }
    return ln_call_any(top, cv, tv, a0, a1, a2, argc);
}
LN_NI uint32_t ln_promise_resolve(LRoot *top, uint32_t cv, uint32_t tv, uint32_t a0, uint32_t a1, uint32_t a2, uint32_t argc) {
    LN_VM;
    if (LIKELY(ln_is_native(cage, tv, BID_PROMISE_CTOR)) && LIKELY(vm->promise_clean_epoch == vm->proto_epoch)
        && LIKELY(vm->async_context_flags == 0u) && LIKELY(argc <= 1u)) {
        uint32_t v = argc == 0 ? SV_UNDEFINED : a0;
        if (TAG(v) != 0) {
            uint32_t p = ln_bump(vm, 24u);
            if (LIKELY(p != 0)) {
                vm->record_box_floor = 0;
                LH(p) = CELL_PROMISE | (1u << 16);
                LW(p + 8u) = vm->promise_proto | ((uint64_t)v << 32);
                LW(p + 16u) = 0;
                return p;
            }
        } else if ((uint8_t)LH(v) == CELL_PROMISE && LF(v + 8u) == vm->promise_proto && LF(v + 20u) == 0) {
            return v;
        }
    }
    return ln_direct(top, cv, tv, a0, a1, a2, argc);
}
/* Drain staged C microtasks directly inside the compact unit without leaving LN_REGS or re-entering Rust per job. */
LN_NI int32_t ln_drain_loop(CallFrame *base_fp, uint64_t *base_regs, const uint32_t *rust_mt_len, const uint8_t *pause_flag, const uint8_t *ovf_flag) {
    LN_VM;
    if (UNLIKELY(vm->lean_base == NULL || vm->lean_owner != &ln_unit || ln_owner_mod == UINT32_MAX
        || vm->cur_module_id != ln_owner_mod || vm->async_context_flags != 0u)) return 1;
    uint32_t *sp = vm->lean_sp, *base = sp + 1, start_mod = ln_owner_mod, left = 2048u;
    if (LN_STACK_FULL((LRoot *)base)) return 1;
    base_fp->saved_ip = NULL;
    base_fp->saved_regs = NULL;
    base_fp->saved_ics = NULL;
    base_fp->regs = base_regs;
    base_fp->this_val = ETAG_UNDEFINED;
    base_fp->num_regs = 0;
    base_fp->dst_reg = 0;
    base_fp->call_len = 0;
    *sp = LN_MARK((uint32_t)(base_fp - vm->frames_base), 1u);
    vm->fp = base_fp;
    vm->entry_fp = base_fp;
    while (vm->c_microtasks_head < vm->c_microtasks_len && left != 0u) {
        if (UNLIKELY(*rust_mt_len != 0u || *pause_flag != 0u || *ovf_flag != 0u || vm->async_context_flags != 0u
            || vm->cur_module_id != start_mod || vm->lean_owner != &ln_unit || ln_owner_mod != start_mod)) return 1;
        if (UNLIKELY(vm->fuel_budget_left == 0u)) break;
        if (UNLIKELY(vm->c_microtasks_head > 0u && vm->c_microtasks_len >= vm->c_microtasks_cap - 16u)) {
            uint32_t h0 = vm->c_microtasks_head, rem = vm->c_microtasks_len - h0;
            memmove(&vm->c_microtasks[0], &vm->c_microtasks[h0], (size_t)rem * sizeof(CMicrotaskJob));
            for (uint32_t i = rem; i < vm->c_microtasks_len; i++) vm->c_microtasks[i] = (CMicrotaskJob){ ETAG_UNDEFINED, ETAG_UNDEFINED, 0u, 0u };
            vm->c_microtasks_len = rem; vm->c_microtasks_head = 0u;
        }
        uint32_t h0 = vm->c_microtasks_head;
        CMicrotaskJob job = vm->c_microtasks[h0];
        if (job.child != 0u) {
            if (job.callback == ETAG_UNDEFINED) {
                vm->c_microtasks[h0] = (CMicrotaskJob){ ETAG_UNDEFINED, ETAG_UNDEFINED, 0u, 0u };
                if (h0 + 1u == vm->c_microtasks_len) { vm->c_microtasks_head = 0u; vm->c_microtasks_len = 0u; }
                else vm->c_microtasks_head = h0 + 1u;
                if (LIKELY(ibex_try_resolve_child_fast(vm, cage, job.child, job.arg))) {
                    vm->fuel_spent++; vm->record_box_floor = 0; left--; continue;
                }
                if (vm->c_microtasks_len == 0u) { vm->c_microtasks[0] = job; vm->c_microtasks_len = 1u; }
                else { vm->c_microtasks_head = h0; vm->c_microtasks[h0] = job; }
                return 1;
            }
            if ((job.callback & PTAG_MASK) == PTAG_OBJECT && (uint8_t)LH((uint32_t)job.callback) == CELL_PROMISE) {
                if (!ibex_adopts_directly(vm, job.callback)) return 1;
                vm->c_microtasks[h0] = (CMicrotaskJob){ ETAG_UNDEFINED, ETAG_UNDEFINED, 0u, 0u };
                if (h0 + 1u == vm->c_microtasks_len) { vm->c_microtasks_head = 0u; vm->c_microtasks_len = 0u; }
                else vm->c_microtasks_head = h0 + 1u;
                if (LIKELY(ibex_try_adopt_promise_fast(vm, cage, (uint32_t)job.callback, job.child))) {
                    vm->fuel_spent++; vm->record_box_floor = 0; left--; continue;
                }
                if (vm->c_microtasks_len == 0u) { vm->c_microtasks[0] = job; vm->c_microtasks_len = 1u; }
                else { vm->c_microtasks_head = h0; vm->c_microtasks[h0] = job; }
                return 1;
            }
        }
        if (LIKELY((job.callback & PTAG_MASK) == PTAG_OBJECT)) {
            uint32_t cb = (uint32_t)job.callback;
            uint64_t h = LH(cb);
            uint32_t cfid = (uint32_t)(h >> 32);
            if (LIKELY((uint8_t)h == CELL_CLOSURE) && LIKELY(LF(cb + OFF_CL_MOD_ID) == start_mod)
                && LIKELY(cfid < LN_FUNCS) && LIKELY(cfid < vm->num_funcs)) {
                const LEntry *f = &ln_tab[cfid];
                uint32_t a0 = SV_UNDEFINED;
                if (LIKELY(f->fn != NULL) && LIKELY(!(f->flags & FUNC_FLAG_CLASS_CTOR))
                    && LIKELY(f->params <= 4u) && LIKELY(f->rest == 0)
                    && LIKELY(vm->funcs[cfid].aot_fn != NULL) && LIKELY(vm->funcs[cfid].code != NULL)
                    && (job.pad != 0u || f->params == 0u || LIKELY(try_pack_sv_fast(vm, cage, job.arg, &a0)))) {
                    vm->c_microtasks[h0] = (CMicrotaskJob){ ETAG_UNDEFINED, ETAG_UNDEFINED, 0u, 0u };
                    if (h0 + 1u == vm->c_microtasks_len) { vm->c_microtasks_head = 0u; vm->c_microtasks_len = 0u; }
                    else vm->c_microtasks_head = h0 + 1u;
                    base_fp->closure = job.callback;
                    base_fp->fn_id = cfid;
                    base_fp->argc = job.pad ? 0u : 1u;
                    base_fp->mod_id = start_mod;
                    vm->cur_ip = vm->funcs[cfid].code;
                    vm->status = DISPATCH_OK;
                    vm->record_box_floor = 0;
                    vm->fuel_spent++;
                    vm->fuel_budget_left++;
                    if (job.child != 0u) vm->c_microtasks[CURRENT_JOB].child = job.child;
                    uint32_t r = f->fn((LRoot *)base, cb, SV_UNDEFINED, a0, SV_UNDEFINED, SV_UNDEFINED, SV_UNDEFINED);
                    vm->lean_sp = sp;
                    vm->fp = base_fp;
                    left--;
                    if (UNLIKELY(r == SV_EMPTY)) return -vm->status;
                    if (job.child != 0u) {
                        CMicrotaskJob *cur = &vm->c_microtasks[CURRENT_JOB];
                        uint64_t rv = UNP(r);
                        if (LIKELY(ibex_try_resolve_child_fast(vm, cage, cur->child, rv))) {
                            cur->child = 0u; vm->record_box_floor = 0;
                        } else { vm->return_val = rv; return 2; }
                    }
                    continue;
                }
            }
        }
        return 1;
    }
    return 0;
}
static int32_t ln_drain(VmState *vm, CallFrame *base_fp, uint64_t *base_regs, const uint32_t *rust_mt_len, const uint8_t *pause_flag, const uint8_t *ovf_flag) {
#ifdef LN_REGS
    uint64_t a, b;
    __asm__ volatile("mov %0, x28\n\tmov %1, x27\n\tmov x28, %2\n\tmov x27, %3"
        : "=&r"(a), "=&r"(b) : "r"(vm), "r"(vm->cage_base) : "memory");
    int32_t rc = ln_drain_loop(base_fp, base_regs, rust_mt_len, pause_flag, ovf_flag);
    __asm__ volatile("mov x28, %0\n\tmov x27, %1" : : "r"(a), "r"(b) : "memory");
    return rc;
#else
    ln_state = vm;
    return ln_drain_loop(base_fp, base_regs, rust_mt_len, pause_flag, ovf_flag);
#endif
}
