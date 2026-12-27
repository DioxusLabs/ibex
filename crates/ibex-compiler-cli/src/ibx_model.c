/* Fixed half of the `ibex3c --ibx --model` search. `ibx_model.rs` emits the model's compiled C,
 * then `State`, `print_buffers`, the `FNS` table and its counts, `MAX_BYTES`, `MARKS`, then this file.
 *
 * Breadth-first over whole states, so the first violation found has the fewest possible steps.
 * States are compared byte for byte; the hash only picks a table slot. */

#define NO_PARENT UINT32_MAX

static State *states;
static uint32_t *parents, *vias, *table;
static uint32_t count, capacity, table_size;

static uint32_t hash_state(const State *s) {
    const uint8_t *b = (const uint8_t *)s;
    uint64_t h = 1469598103934665603ull;
    for (size_t i = 0; i < sizeof *s; i++) h = (h ^ b[i]) * 1099511628211ull;
    return (uint32_t)(h ^ (h >> 32));
}

/* Decode input combination `n` of `f` into argument values, last argument fastest. */
static void decode_args(const Fn *f, uint32_t n, int64_t *args) {
    for (int i = f->arg_count - 1; i >= 0; i--) {
        args[i] = f->args[i].lo + n % f->args[i].count;
        n /= f->args[i].count;
    }
}

static void print_call(const Fn *f, uint32_t n) {
    int64_t args[MAX_ARGS];
    decode_args(f, n, args);
    printf("%s(", f->label);
    for (int i = 0; i < f->arg_count; i++) {
        printf("%s%s=", i ? ", " : "", f->args[i].name);
        if (f->args[i].is_bool) printf("%s", args[i] ? "true" : "false");
        else printf("%lld", (long long)args[i]);
    }
    printf(")");
}

/* `vias` packs the function (high 12 bits) and its input combination (low 20). */
static void print_step(uint32_t via, const State *after, const State *before) {
    printf("  ");
    print_call(&FNS[via >> 20], via & 0xfffffu);
    printf("\n");
    if (after) print_buffers(after, before);
}

static void print_path(uint32_t at) {
    if (parents[at] != NO_PARENT) print_path(parents[at]);
    print_step(vias[at], &states[at], parents[at] == NO_PARENT ? NULL : &states[parents[at]]);
}

static int stop(const char *why) {
    printf("INCOMPLETE: %s after %u states\n", why, count);
    return 3;
}

static int grow(void) {
    uint32_t cap = capacity ? capacity * 2 : 1024;
    if (capacity >= 1u << 30 || (size_t)cap * (sizeof(State) + 16) > MAX_BYTES) return 0;
    State *s = realloc(states, (size_t)cap * sizeof *s);
    if (s) states = s;
    uint32_t *p = realloc(parents, (size_t)cap * sizeof *p);
    if (p) parents = p;
    uint32_t *v = realloc(vias, (size_t)cap * sizeof *v);
    if (v) vias = v;
    uint32_t *t = calloc((size_t)cap * 2, sizeof *t);
    if (!s || !p || !v || !t) return 0;
    free(table);
    table = t;
    table_size = cap * 2;
    capacity = cap;
    for (uint32_t i = 0; i < count; i++) {
        uint32_t at = hash_state(&states[i]) & (table_size - 1);
        while (table[at]) at = (at + 1) & (table_size - 1);
        table[at] = i + 1;
    }
    return 1;
}

/* Add `next` if it is new and check every invariant on it. Returns 0, or the exit code to stop with. */
static int visit(const State *next, uint32_t parent, uint32_t via) {
    if (count == capacity && !grow()) return stop("out of memory for states");
    uint32_t at = hash_state(next) & (table_size - 1);
    while (table[at]) {
        if (!memcmp(&states[table[at] - 1], next, sizeof *next)) return 0;
        at = (at + 1) & (table_size - 1);
    }
    states[count] = *next;
    parents[count] = parent;
    vias[count] = via;
    table[at] = ++count;
    for (int f = FIRST_ALWAYS; f < FN_COUNT; f++) {
        uint8_t ok = 0;
        const char *msg = NULL;
        uint32_t trap = FNS[f].call(&states[count - 1], NULL, &ok, &msg);
        if (!trap && ok) continue;
        printf("VIOLATED: %s %s\n", FNS[f].label, trap ? (msg ? msg : "trapped") : "returned false");
        print_path(count - 1);
        return 1;
    }
    return 0;
}

/* Read back by `ibx_model.rs`; not shown as is. */
static void print_never_ran(void) {
    printf("@never");
    for (uint32_t i = 0; i < MARK_COUNT; i++) {
        if (!ibx_ran[MARKS[i]]) printf(" %u", MARKS[i]);
    }
}

int main(void) {
    static State next;
    int64_t args[MAX_ARGS];
    uint64_t calls = 0, cut = 0;
    static uint64_t stepped[FN_COUNT];
    int code;
    for (uint32_t n = 0; n < FNS[0].combinations; n++) {
        const char *msg = NULL;
        memset(&next, 0, sizeof next);
        decode_args(&FNS[0], n, args);
        if (FNS[0].call(&next, args, NULL, &msg)) {
            printf("VIOLATED: %s\n", msg ? msg : "trapped");
            print_step(n, NULL, NULL);
            return 1;
        }
        if ((code = visit(&next, NO_PARENT, n))) return code;
    }
    uint32_t starts = count;
    for (uint32_t at = 0; at < count; at++) {
        if (HAS_BOUND) {
            uint8_t inside = 0;
            const char *msg = NULL;
            if (FNS[1].call(&states[at], NULL, &inside, &msg)) {
                printf("VIOLATED: %s %s\n", FNS[1].label, msg ? msg : "trapped");
                print_path(at);
                return 1;
            }
            if (!inside) {
                cut++;
                continue;
            }
        }
        for (uint32_t f = FIRST_ACTION; f < FIRST_ALWAYS; f++) {
            for (uint32_t n = 0; n < FNS[f].combinations; n++) {
                uint8_t enabled = 0;
                const char *msg = NULL;
                next = states[at];
                decode_args(&FNS[f], n, args);
                calls++;
                uint32_t trap = FNS[f].call(&next, args, &enabled, &msg);
                int wrote = !trap && !enabled && memcmp(&next, &states[at], sizeof next);
                if (trap || wrote) {
                    printf("VIOLATED: %s\n",
                           wrote ? "returned false but changed the state" : msg ? msg : "trapped");
                    print_path(at);
                    print_step(f << 20 | n, wrote ? &next : NULL, &states[at]);
                    return 1;
                }
                if (!enabled) continue;
                stepped[f]++;
                if ((code = visit(&next, at, f << 20 | n))) return code;
            }
        }
    }
    int idle = 0;
    for (int f = FIRST_ACTION; f < FIRST_ALWAYS; f++) {
        if (stepped[f]) continue;
        printf("INCOMPLETE: %s never returned true, so this search says nothing about it\n", FNS[f].label);
        idle = 1;
    }
    if (idle) {
        print_never_ran();
        return 3;
    }
    printf(cut ? "HOLDS WITHIN BOUND" : "HOLDS");
    printf(": %u states from %u start%s, %llu calls", count, starts, starts == 1 ? "" : "s",
           (unsigned long long)calls);
    if (cut) printf(", %llu states outside modelBound not expanded", (unsigned long long)cut);
    printf("\n");
    print_never_ran();
    return 0;
}
