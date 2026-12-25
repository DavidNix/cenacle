// All allocating Lua operations run under lua_pcall. Lua errors use longjmp,
// which must never cross Rust frames. Only the dispatcher can load text.
#include <lua.h>
#include <lauxlib.h>
#include <lualib.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if LUA_VERSION_NUM < 504
#error Lua 5.4 or newer is required
#endif

// Preorder JSON tree shared with lua.rs. Strings are borrowed during the call.
// Arrays store a count of children, objects a count of key/value pairs.
enum { NIL, BOOL, INTEGER, NUMBER, STRING, ARRAY, OBJECT };
typedef struct {
    const char *data;
    size_t len;
    int64_t integer;
    double number;
    int kind;
} token;

typedef struct {
    lua_State *L;
    size_t used;
    unsigned ticks;
    const token *input;
    token *output;
    size_t capacity, written, bytes;
    const char *action;
} vm;

static void *allocate(void *ctx, void *ptr, size_t old, size_t size) {
    vm *v = ctx;
    if (!ptr) old = 0;
    if (!size) {
        v->used -= old;
        free(ptr);
        return NULL;
    }
    size_t remaining = v->used - old;
    if (size > 32 * 1024 * 1024 - remaining) return NULL;
    void *next = realloc(ptr, size);
    if (next) v->used = remaining + size;
    return next;
}

static void budget(lua_State *L, lua_Debug *unused) {
    (void)unused;
    void *ctx;
    lua_getallocf(L, &ctx);
    vm *v = ctx;
    if (++v->ticks >= 2000) luaL_error(L, "Lua instruction limit exceeded");
}

// Leave an allowlist on the stack, including for the string method syntax.
// No protected calls that could swallow the instruction budget exception.
static void subset(lua_State *L, const char *const fields[]) {
    lua_newtable(L);
    for (int i = 0; fields[i]; i++) {
        lua_getfield(L, -2, fields[i]);
        lua_setfield(L, -2, fields[i]);
    }
    lua_remove(L, -2);
}

static int initialize(lua_State *L) {
    luaL_requiref(L, "_G", luaopen_base, 1);
    subset(L, (const char *[]){"assert","error","ipairs","next","pairs",
                              "select","tonumber","tostring","type","load",NULL});

    luaL_requiref(L, LUA_STRLIBNAME, luaopen_string, 0);
    subset(L, (const char *[]){"byte","char","format","len","lower","sub","upper",NULL});
    lua_pushliteral(L, "");
    lua_newtable(L);
    lua_pushvalue(L, -3);
    lua_setfield(L, -2, "__index");
    lua_setmetatable(L, -2);
    lua_pop(L, 1);
    lua_setfield(L, -2, "string");

    luaL_requiref(L, LUA_TABLIBNAME, luaopen_table, 0);
    subset(L, (const char *[]){"concat","insert","remove","unpack",NULL});
    lua_setfield(L, -2, "table");
    return 1;
}

vm *cenacle_lua_new(const char *source, size_t len, char *err, size_t cap) {
    vm *v = calloc(1, sizeof(*v));
    if (!v) return NULL;
#if LUA_VERSION_NUM >= 505
    v->L = lua_newstate(allocate, v, luaL_makeseed(NULL));
#else
    v->L = lua_newstate(allocate, v);
#endif
    lua_State *L = v->L;
    if (!L) { free(v); return NULL; }
    lua_pushcfunction(L, initialize);
    if (lua_pcall(L, 0, 1, 0) != LUA_OK ||
        luaL_loadbufferx(L, source, len, "=cenacle", "t") != LUA_OK) {
        const char *msg = lua_type(L, -1) == LUA_TSTRING ? lua_tostring(L, -1) : "cannot compile Lua";
        snprintf(err, cap, "%s", msg);
        lua_close(L);
        free(v);
        return NULL;
    }
    // Keep the environment and compiled function rooted in stack slots 1, 2.
    lua_pushvalue(L, 1);
    lua_setupvalue(L, 2, 1);
    lua_sethook(L, budget, LUA_MASKCOUNT, 1000);
    return v;
}

void cenacle_lua_free(vm *v) {
    lua_close(v->L);
    free(v);
}

static void push(lua_State *L, vm *v) {
    luaL_checkstack(L, 4, "nested JSON");
    const token *t = v->input++;
    switch (t->kind) {
    case NIL: lua_pushnil(L); break;
    case BOOL: lua_pushboolean(L, t->integer != 0); break;
    case INTEGER: lua_pushinteger(L, t->integer); break;
    case NUMBER: lua_pushnumber(L, t->number); break;
    case STRING: lua_pushlstring(L, t->data, t->len); break;
    case ARRAY:
        lua_createtable(L, (int)t->len, 0);
        for (size_t i = 1; i <= t->len; i++) {
            push(L, v);
            lua_rawseti(L, -2, i);
        }
        break;
    case OBJECT:
        lua_createtable(L, 0, (int)t->len);
        for (size_t i = 0; i < t->len; i++) {
            push(L, v);
            push(L, v);
            lua_rawset(L, -3);
        }
        break;
    }
}

static void collect(lua_State *L, vm *v, int depth) {
    if (depth > 48 || v->written >= v->capacity)
        luaL_error(L, "Lua result too large or recursive");
    luaL_checkstack(L, 4, "nested Lua result");
    token *t = &v->output[v->written++];
    *t = (token){0};
    switch (lua_type(L, -1)) {
    case LUA_TNIL: break;
    case LUA_TBOOLEAN:
        t->kind = BOOL;
        t->integer = lua_toboolean(L, -1);
        break;
    case LUA_TNUMBER:
        if (lua_isinteger(L, -1)) {
            t->kind = INTEGER;
            t->integer = lua_tointeger(L, -1);
        } else {
            t->kind = NUMBER;
            t->number = lua_tonumber(L, -1);
        }
        break;
    case LUA_TSTRING:
        t->kind = STRING;
        t->data = lua_tolstring(L, -1, &t->len);
        v->bytes += t->len;
        if (v->bytes > 16 * 1024 * 1024) luaL_error(L, "Lua result exceeds 16 MiB");
        break;
    case LUA_TTABLE: {
        size_t count = lua_rawlen(L, -1);
        if (count > v->capacity - v->written) luaL_error(L, "Lua array too large");
        t->kind = count ? ARRAY : OBJECT;
        lua_pushnil(L);
        while (lua_next(L, -2)) {
            if (count) {
                if (!lua_isinteger(L, -2) || lua_tointeger(L, -2) < 1 ||
                    (size_t)lua_tointeger(L, -2) > count)
                    luaL_error(L, "expected a dense Lua array");
            } else {
                if (lua_type(L, -2) != LUA_TSTRING) luaL_error(L, "expected string keys");
                lua_pushvalue(L, -2);
                collect(L, v, depth + 1);
                lua_pop(L, 1);
                collect(L, v, depth + 1);
            }
            t->len++;
            lua_pop(L, 1);
        }
        if (count && count != t->len) luaL_error(L, "expected a dense Lua array");
        for (size_t i = 1; i <= count; i++) {
            lua_rawgeti(L, -1, i);
            collect(L, v, depth + 1);
            lua_pop(L, 1);
        }
        break;
    }
    default: luaL_error(L, "expected JSON-compatible Lua result");
    }
}

static int run(lua_State *L) {
    vm *v = lua_touserdata(L, 1);
    lua_pushstring(L, v->action);
    push(L, v);
    lua_call(L, 2, 1);
    collect(L, v, 0);
    return 1;
}

size_t cenacle_lua_call(vm *v, const char *action, const token *input,
                        token *output, size_t capacity, char *err, size_t cap) {
    lua_State *L = v->L;
    v->input = input;
    v->action = action;
    v->output = output;
    v->capacity = capacity;
    v->written = 0;
    lua_settop(L, 2);
    lua_pushcfunction(L, run);
    lua_pushlightuserdata(L, v);
    lua_pushvalue(L, 2);
    if (lua_pcall(L, 2, 1, 0) != LUA_OK) {
        const char *msg = lua_type(L, -1) == LUA_TSTRING ? lua_tostring(L, -1) : "Lua failed";
        snprintf(err, cap, "%s", msg);
        return 0;
    }
    // The return value stays on the stack until the next call, keeping all
    // string keys and values alive while Rust copies the result.
    return v->written;
}
