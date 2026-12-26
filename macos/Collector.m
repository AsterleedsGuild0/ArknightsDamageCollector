// Native, bounded, read-only collector. Requires no Python at runtime.
#import <Foundation/Foundation.h>
#include <CommonCrypto/CommonDigest.h>
#include <math.h>
#include <fcntl.h>
#include <sys/file.h>
#include "MemoryReader.h"

static mach_port_t target_port;
static uint64_t module_base;
static size_t sample_bytes;
static NSMutableSet<NSString *> *validated_types;

static void require(BOOL value, NSString *reason) {
    if (!value) @throw [NSException exceptionWithName:@"RejectedSnapshot" reason:reason userInfo:nil];
}

static BOOL pointer(uint64_t value) {
    return value >= 0x10000 && value < 0x7fffffffffff && !(value & 7);
}

static void read_bytes(uint64_t address, void *bytes, size_t length) {
    require(address >= 0x10000 && length > 0 && length <= 4096 &&
            address <= 0x7fffffffffff - length, @"invalid read extent");
    require(sample_bytes + length <= 1024 * 1024, @"sample read budget exceeded");
    sample_bytes += length;
    require(read_exact(target_port, address, bytes, length) == KERN_SUCCESS, @"memory read failed");
#ifdef DPS_COLLECTOR_TEST
    extern void collector_test_after_read(uint64_t address);
    collector_test_after_read(address);
#endif
}

static uint64_t ptr(uint64_t address) {
    uint64_t value; read_bytes(address, &value, sizeof(value)); return value;
}

static uint32_t u32(uint64_t address) {
    uint32_t value; read_bytes(address, &value, sizeof(value)); return value;
}

static BOOL class_is(uint64_t klass, const char *name, const char *space) {
    require(pointer(klass), @"invalid class pointer");
    NSString *key = [NSString stringWithFormat:@"%llx:%s:%s", klass, space, name];
    if ([validated_types containsObject:key]) return YES;
    require(validated_types.count < 64, @"managed type cache exceeds bound");
    uint64_t names[2]; read_bytes(klass + 16, names, sizeof(names));
    const char *expected[2] = {name, space};
    for (int i = 0; i < 2; i++) {
        char text[64]; size_t length = strlen(expected[i]);
        require(length < sizeof(text), @"type name too long");
        read_bytes(names[i], text, length + 1);
        if (memcmp(text, expected[i], length + 1)) return NO;
    }
    [validated_types addObject:key];
    return YES;
}

static void check_object(uint64_t object, const char *name, const char *space) {
    require(pointer(object), @"invalid object pointer");
    require(class_is(ptr(object), name, space), @"unexpected managed object type");
}

typedef struct {
    uint64_t items;
    uint32_t count, version;
    uint64_t capacity;
} ResourceList;

typedef enum { CharacterRows, DamageCounters } ListKind;

static ResourceList read_list(uint64_t object, ListKind kind) {
    require(pointer(object), @"invalid list object");
    ResourceList list = {0}; read_bytes(object + 16, &list, 16);
    require(list.count <= (kind == DamageCounters ? 6 : 128), @"list count exceeds bound");
    if (list.items || list.count) {
        require(pointer(list.items), @"invalid list array");
        if (kind == DamageCounters) check_object(list.items, "Single[]", "System");
        else check_object(list.items, "KeyValuePair`2[]", "System.Collections.Generic");
        list.capacity = ptr(list.items + 24);
    }
    require(list.count <= list.capacity && list.capacity <= 65536, @"invalid list capacity");
    return list;
}

static void same_list(uint64_t object, ResourceList list, ListKind kind) {
    ResourceList current = read_list(object, kind);
    require(!memcmp(&list, &current, sizeof(list)), @"list changed during snapshot");
}

static NSDictionary *waiting(NSString *reason) {
    return @{@"status": @"waiting", @"reason": reason};
}

static NSString *board_string(uint64_t object, unsigned maximum) {
    check_object(object, "String", "System");
    uint32_t length = u32(object + 16);
    require(length > 0 && length <= maximum && maximum <= 160, @"invalid board string length");
    uint16_t units[160]; char ascii[161] = {0};
    read_bytes(object + 20, units, length * 2);
    for (unsigned i = 0; i < length; i++) {
        unsigned c = units[i];
        require((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') ||
                c == '_' || c == '#' || c == '.' || c == '-' || c == '/', @"invalid board string");
        ascii[i] = (char)c;
    }
    return [NSString stringWithUTF8String:ascii];
}

static NSData *board_array(uint64_t array, size_t bytes) {
    require(bytes <= 128 * 128 * 8, @"board array exceeds bound");
    NSMutableData *data = [NSMutableData dataWithLength:bytes];
    for (size_t offset = 0; offset < bytes; offset += 4096)
        read_bytes(array + 32 + offset, (uint8_t *)data.mutableBytes + offset, MIN((size_t)4096, bytes - offset));
    return data;
}

// A missing tile is harmless. An observed interruption also invalidates the
// next rate interval, even though the preceding counters are still valid.
static BOOL same_activity(uint32_t observed, uint32_t expected, BOOL *interrupted) {
    if (observed != expected && interrupted) *interrupted = YES;
    return observed == expected;
}

// Candidate geometry only. A side match cannot attest local card ownership.
// The bridge omits unverified candidates from the UI and public feed.
static NSDictionary *board_snapshot(uint64_t controller, BOOL *interrupted) {
    if (!same_activity(u32(controller + 24), 1, interrupted)) return nil;
    uint64_t level = ptr(controller + 720);
    if (!level) return nil;
    NSString *identifier = board_string(level, 160);
    uint64_t map = ptr(controller + 360); check_object(map, "MapData", "Torappu");
    uint64_t grid = ptr(map + 16); check_object(grid, "Int16[,]", "System");
    uint64_t dimensions = ptr(grid + 16), bounds[4];
    require(pointer(dimensions), @"invalid board dimensions");
    read_bytes(dimensions, bounds, sizeof(bounds));
    uint64_t rows = bounds[0], cols = bounds[2];
    require(rows > 0 && rows <= 128 && cols > 0 && cols <= 128 && bounds[1] == 0 && bounds[3] == 0 &&
            ptr(grid + 24) == rows * cols, @"invalid board dimensions");
    NSData *cells = board_array(grid, (size_t)(rows * cols * 2));
    uint64_t tiles = ptr(map + 24); check_object(tiles, "TileData[]", "Torappu");
    uint64_t tileCount = ptr(tiles + 24);
    require(tileCount > 0 && tileCount <= 128 * 128, @"invalid board tile count");
    NSData *tileData = board_array(tiles, (size_t)(tileCount * 8));
    uint64_t manager = ptr(controller + 704); check_object(manager, "UnitManager", "Torappu.Battle");
    uint64_t characters = ptr(manager + 24); check_object(characters, "UnorderedArray`1", "Torappu");
    uint64_t items = ptr(characters + 16); check_object(items, "Unit[]", "Torappu.Battle");
    uint32_t count = u32(characters + 32);
    require(count <= 1024 && count <= ptr(items + 24), @"invalid board unit count");
    NSData *slots = board_array(items, count * 8);
    NSMutableArray *units = [NSMutableArray array];
    for (unsigned i = 0; i < count; i++) {
        uint64_t unit; memcpy(&unit, (const uint8_t *)slots.bytes + i * 8, 8);
        require(pointer(unit), @"invalid board unit");
        if (!class_is(ptr(unit), "Character", "Torappu.Battle") || u32(unit + 32) != 1) continue;
        NSString *key = board_string(ptr(unit + 328), 110);
        if (![key hasPrefix:@"char_"]) continue;
        uint64_t tile = ptr(unit + 976); if (!tile) continue;
        check_object(tile, "Tile", "Torappu.Battle");
        uint64_t data = ptr(tile + 80); check_object(data, "TileData", "Torappu");
        uint32_t height = u32(data + 24);
        // Uncalibrated tile types are omitted instead of being projected as ground tiles.
        if (height > 1) continue;
        int64_t index = -1;
        for (uint64_t j = 0; j < tileCount; j++) {
            uint64_t candidate; memcpy(&candidate, (const uint8_t *)tileData.bytes + j * 8, 8);
            if (candidate == data) { index = (int64_t)j; break; }
        }
        if (index < 0) continue;
        int64_t place = -1; unsigned matches = 0;
        for (uint64_t j = 0; j < rows * cols; j++) {
            int16_t cell; memcpy(&cell, (const uint8_t *)cells.bytes + j * 2, 2);
            if (cell == index) { place = (int64_t)j; matches++; }
        }
        if (matches == 1) {
            require(units.count < 128, @"too many deployed board units");
            [units addObject:@{@"key": key, @"col": @((uint64_t)place % cols),
                               @"row": @((uint64_t)place / cols), @"height": @(height)}];
        }
        require(ptr(unit + 976) == tile && ptr(tile + 80) == data && u32(unit + 32) == 1,
                @"unit moved during placement read");
    }
    require([slots isEqualToData:board_array(items, count * 8)] && ptr(controller + 704) == manager &&
            ptr(manager + 24) == characters && ptr(characters + 16) == items && u32(characters + 32) == count &&
            ptr(controller + 360) == map && ptr(map + 16) == grid && ptr(map + 24) == tiles &&
            ptr(controller + 720) == level && same_activity(u32(controller + 24), 1, interrupted), @"board changed during read");
    return @{@"level": identifier, @"width": @(cols), @"height": @(rows), @"units": units};
}

static void same_battle(const uint64_t identities[][2], size_t count, uint64_t controller,
                        uint64_t statics, const uint8_t tick[12], uint32_t state, uint32_t side,
                        BOOL *interrupted, BOOL *rewound) {
    @try {
        for (size_t i = 0; i < count; i++)
            require(ptr(identities[i][0]) == identities[i][1], @"battle identity changed");
    } @catch (NSException *error) {
        // Losing the counter source breaks continuity even when placement is optional.
        if (interrupted) *interrupted = YES;
        @throw;
    }
    uint8_t current[12]; read_bytes(statics + 20, current, sizeof(current));
    if (interrupted) {
        uint32_t before, after;
        int64_t oldTime, newTime;
        memcpy(&before, tick, 4); memcpy(&after, current, 4);
        memcpy(&oldTime, tick + 4, 8); memcpy(&newTime, current + 4, 8);
        if (after < before || newTime < oldTime) {
            *interrupted = YES;
            if (rewound) *rewound = YES;
        }
    }
    BOOL active = same_activity(u32(controller + 24), side, interrupted);
    require(active && !memcmp(tick, current, sizeof(current)) && same_activity(u32(controller + 552), state, interrupted),
            @"battle advanced during snapshot");
}

static NSDictionary *snapshot(void) {
    uint64_t root = module_base + 0xbb23c58, klass = ptr(root);
    if (klass == 0x20015091) return waiting(@"battle_type_not_initialized");
    require(class_is(klass, "BattleController", "Torappu.Battle"), @"unexpected battle root type");
    uint64_t parent = ptr(klass + 88);
    require(class_is(parent, "SingletonMonoBehaviour`1", "Torappu"), @"unexpected singleton type");
    uint64_t singleton = ptr(parent + 184);
    if (!singleton) return waiting(@"no_battle_controller");
    require(pointer(singleton), @"invalid singleton storage");
    uint64_t controller = ptr(singleton);
    if (!controller) return waiting(@"no_battle_controller");
    require(pointer(controller) && ptr(controller) == klass, @"invalid battle controller");
    uint64_t mode = ptr(controller + 376);
    if (!mode) return waiting(@"no_game_mode");
    require(pointer(mode), @"invalid game mode");
    if (!class_is(ptr(mode), "AutoChessGameMode", "")) return waiting(@"not_supported_autochess_mode");
    uint64_t native = ptr(controller + 16), logger = ptr(controller + 224);
    // An absent peer does not make an invalid, non-null reference valid.
    if (native) require(pointer(native), @"invalid native controller");
    if (logger) {
        check_object(logger, "BattleLogger", "Torappu.Battle");
        require(ptr(logger + 24) == controller, @"logger has another owner");
    }
    if (!native || !logger) return waiting(@"no_live_battle_logger");
    uint64_t stats = ptr(logger + 48);
    if (!stats) return waiting(@"no_stats");
    check_object(stats, "BattleStats", "");
    uint64_t rows = ptr(stats + 48);
    if (!rows) return waiting(@"no_character_stats");
    check_object(rows, "ListDict`2", "Torappu");
    uint64_t level = ptr(controller + 352), statics = ptr(klass + 184);
    require((!level || pointer(level)) && pointer(statics), @"invalid level or clock");
    uint8_t tick[12]; read_bytes(statics + 20, tick, sizeof(tick));
    uint32_t frame; int64_t fixed_time;
    memcpy(&frame, tick, 4); memcpy(&fixed_time, tick + 4, 8);
    uint32_t state = u32(controller + 552);
    uint32_t side = u32(controller + 24);
    require(side <= 1, @"invalid player side");
    require(state <= 3 && fixed_time >= 0 && fixed_time < 259200LL * (1LL << 32), @"invalid battle clock or state");
    ResourceList list = read_list(rows, CharacterRows);
    uint64_t entries[256] = {0}, current_entries[256] = {0};
    if (list.count) read_bytes(list.items + 32, entries, list.count * 16);
    NSMutableDictionary *operators = [NSMutableDictionary dictionary];
    for (unsigned i = 0; i < list.count; i++) {
        uint64_t key = entries[2 * i], row = entries[2 * i + 1];
        check_object(key, "String", "System");
        uint32_t length = u32(key + 16);
        require(length >= 1 && length <= 110, @"invalid character key length");
        uint16_t units[110]; char ascii[111] = {0};
        read_bytes(key + 20, units, length * 2);
        for (unsigned j = 0; j < length; j++) {
            unsigned c = units[j];
            require((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                    (c >= '0' && c <= '9') || c == '_' || c == '#' || c == '.' || c == '-', @"invalid character key");
            ascii[j] = (char)c;
        }
        if (strncmp(ascii, "char_", 5)) continue;
        NSString *identifier = [NSString stringWithUTF8String:ascii];
        require(operators[identifier] == nil, @"duplicate character key");
        check_object(row, "CharAdvancedStats", "");
        uint64_t damage = ptr(row + 56);
        check_object(damage, "List`1", "System.Collections.Generic");
        ResourceList damage_list = read_list(damage, DamageCounters);
        require(damage_list.count == 6, @"expected six damage slots");
        float values[6]; read_bytes(damage_list.items + 32, values, sizeof(values));
        unsigned indices[5] = {1, 2, 3, 4, 5};
        for (unsigned j = 0; j < 5; j++)
            require(isfinite(values[indices[j]]) && values[indices[j]] >= 0 && values[indices[j]] <= 1e15,
                    @"invalid damage or healing counter");
        operators[identifier] = @{@"physical": @(values[1]), @"arts": @(values[2]),
                                 @"true_damage": @(values[3]), @"elemental": @(values[5]),
                                 @"healing": @(values[4])};
        require(ptr(row + 56) == damage, @"damage array changed");
        same_list(damage, damage_list, DamageCounters);
    }
    if (list.count) {
        read_bytes(list.items + 32, current_entries, list.count * 16);
        require(!memcmp(entries, current_entries, list.count * 16), @"character rows changed");
    }
    same_list(rows, list, CharacterRows);
    const uint64_t identities[][2] = {{root, klass}, {klass + 88, parent}, {parent + 184, singleton},
        {singleton, controller}, {controller, klass}, {controller + 376, mode}, {controller + 16, native},
        {controller + 224, logger}, {logger + 24, controller}, {logger + 48, stats}, {controller + 352, level},
        {stats + 48, rows}, {klass + 184, statics}};
    const size_t identity_count = sizeof(identities) / sizeof(identities[0]);
    // Validate the counters first. A later race in optional placement cannot discard them.
    same_battle(identities, identity_count, controller, statics, tick, state, side, NULL, NULL);
    BOOL interrupted = NO, rewound = NO;
    NSDictionary *board = nil;
    if (state != 3 && side == 1) {
        @try {
            board = board_snapshot(controller, &interrupted);
        }
        @catch (NSException *error) { (void)error; /* Bad geometry alone does not break a rate window. */ }
        // An invalid slot may have thrown before the activity check.
        @try {
            same_battle(identities, identity_count, controller, statics, tick, state, side, &interrupted, &rewound);
        }
        @catch (NSException *error) { (void)error; board = nil; }
    }
    NSString *identity = [NSString stringWithFormat:@"%llx-%llx-%llx-%llx-%llx-%llx", controller, native, logger, stats, level, mode];
    NSMutableDictionary *result = [@{@"status": @"live", @"layout": @"macos-copy-ios-2.8.01", @"battle_token": identity, @"frame": @(frame),
             @"game_seconds": @(fixed_time / 4294967296.0), @"ended": @(state == 3),
             @"operators": operators, @"battle_active": [NSNumber numberWithBool:side == 1], @"source": @"read_only_process_memory"} mutableCopy];
    if (board) result[@"board"] = board;
    if (interrupted) result[@"interrupted_after"] = @YES;
    if (rewound) result[@"reset_after"] = @YES;
    return result;
}

static BOOL known_metadata(NSString *app) {
    NSString *path = [app stringByAppendingPathComponent:@"Data/Managed/Metadata/global-metadata.dat"];
    NSInputStream *stream = [NSInputStream inputStreamWithFileAtPath:path]; [stream open];
    CC_SHA256_CTX hash; CC_SHA256_Init(&hash);
    uint8_t buffer[65536]; NSInteger count;
    while ((count = [stream read:buffer maxLength:sizeof(buffer)]) > 0) CC_SHA256_Update(&hash, buffer, (CC_LONG)count);
    [stream close]; if (count < 0) return NO;
    unsigned char digest[CC_SHA256_DIGEST_LENGTH]; CC_SHA256_Final(digest, &hash);
    char hex[65] = {0}; for (int i = 0; i < 32; i++) snprintf(hex + 2 * i, 3, "%02x", digest[i]);
    return !strcmp(hex, "bb5be8ee6fe7ad3621b17cc5ef990da3c3551c13e7a83af2af6c5125c1dea486");
}

static int collector_lock(int fd) {
    if (fd < 0) return 74;
    if (flock(fd, LOCK_EX | LOCK_NB) == 0) return 0;
    return errno == EWOULDBLOCK || errno == EAGAIN ? 75 : 74;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc < 3 || argc > 5) return 64;
        char *end = NULL; long number = strtol(argv[1], &end, 10);
        if (!*argv[1] || *end || number <= 1 || number > INT_MAX) return 64;
        unsigned samples = 0, interval = 500;
        if (argc >= 4) { unsigned long n = strtoul(argv[3], &end, 10); if (!*argv[3] || *end || n > 1000000) return 64; samples = (unsigned)n; }
        if (argc >= 5) { unsigned long n = strtoul(argv[4], &end, 10); if (!*argv[4] || *end || n < 100 || n > 5000) return 64; interval = (unsigned)n; }
        NSString *app = [[NSString stringWithUTF8String:argv[2]] stringByResolvingSymlinksInPath];
        NSDictionary *info = [NSDictionary dictionaryWithContentsOfFile:[app stringByAppendingPathComponent:@"Info.plist"]];
        NSString *dataBundle = info[@"DamageProbeDataBundlePath"] ?: app;
        if (![info[@"CFBundleIdentifier"] isEqual:@"local.arknights.damageprobe.catalyst.20261207"] ||
            ![info[@"CFBundleShortVersionString"] isEqual:@"2.8.01"] || !known_metadata(dataBundle)) {
            fprintf(stderr, "Unsupported experiment or game metadata\n"); return 65;
        }
        NSString *exe = [app stringByAppendingPathComponent:@"Arknights"];
        NSString *unity = [app stringByAppendingPathComponent:@"Frameworks/UnityFramework.framework/UnityFramework"];
        static char copy_executable_buf[PATH_MAX], copy_unity_buf[PATH_MAX];
        if (![exe getFileSystemRepresentation:copy_executable_buf maxLength:sizeof(copy_executable_buf)] ||
            ![unity getFileSystemRepresentation:copy_unity_buf maxLength:sizeof(copy_unity_buf)]) {
            return 65;
        }
        copy_executable = copy_executable_buf; copy_unity = copy_unity_buf;
        pid_t pid = (pid_t)number; struct proc_bsdinfo before = {0}, current = {0};
        if (!same_process(pid, copy_executable, &before)) return 65;
        NSString *lockDirectory = [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Application Support/ArknightsDamageCollector"];
        if (![[NSFileManager defaultManager] createDirectoryAtPath:lockDirectory withIntermediateDirectories:YES attributes:@{NSFilePosixPermissions: @0700} error:nil]) return 74;
        NSString *lockPath = [lockDirectory stringByAppendingPathComponent:@"collector.lock"];
        int lockFD = open(lockPath.fileSystemRepresentation, O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0600);
        int lockStatus = collector_lock(lockFD);
        if (lockStatus != 0) { if (lockFD >= 0) close(lockFD); return lockStatus; }
        read_port_fn fn = (read_port_fn)dlsym(RTLD_DEFAULT, "task_read_for_pid");
        int rc = fn ? fn(mach_task_self(), pid, &target_port) : -1;
        if (rc != KERN_SUCCESS) { close(lockFD); return 66; }
        if (!same_process(pid, copy_executable, &current) || before.pbi_start_tvsec != current.pbi_start_tvsec ||
            before.pbi_start_tvusec != current.pbi_start_tvusec) { mach_port_deallocate(mach_task_self(), target_port); close(lockFD); return 65; }
        module_base = unity_base(target_port);
        if (!module_base) { mach_port_deallocate(mach_task_self(), target_port); close(lockFD); return 67; }
        validated_types = [NSMutableSet set]; setvbuf(stdout, NULL, _IOLBF, 0);
        for (uint64_t i = 0; samples == 0 || i < samples; i++) {
            @autoreleasepool {
                if (!same_process(pid, copy_executable, &current) || before.pbi_start_tvsec != current.pbi_start_tvsec ||
                    before.pbi_start_tvusec != current.pbi_start_tvusec) break;
                sample_bytes = 0; NSMutableDictionary *result;
                @try { result = [snapshot() mutableCopy]; }
                @catch (NSException *error) {
                    result = [@{@"status": @"rejected_snapshot", @"reason": error.reason ?: @"unknown read failure"} mutableCopy];
                }
                result[@"observed_epoch"] = @([NSDate date].timeIntervalSince1970);
                NSData *json = [NSJSONSerialization dataWithJSONObject:result options:NSJSONWritingSortedKeys error:nil];
                if (!json || fwrite(json.bytes, 1, json.length, stdout) != json.length || putchar('\n') == EOF || ferror(stdout)) break;
            }
            if (samples == 0 || i + 1 < samples) usleep(interval * 1000);
        }
        mach_port_deallocate(mach_task_self(), target_port);
        close(lockFD);
        return 0;
    }
}
