// Synthetic objects live in this test process. No game is opened or modified.
#define DPS_COLLECTOR_TEST 1
#define main collector_program_main
#include "Collector.m"
#undef main

static uint64_t race_address, race_clock;
static BOOL switch_to_inactive;
static uint64_t clear_also;
void collector_test_after_read(uint64_t address) {
    if (address == race_address && race_clock) {
        uint32_t *value = (uint32_t *)(uintptr_t)race_clock;
        *value = switch_to_inactive ? 0 : *value + 1;
        if (clear_also) *(uint32_t *)(uintptr_t)clear_also = 0;
        race_address = 0;
    }
}
static uint64_t area(size_t size) { return (uint64_t)(uintptr_t)calloc(1, size); }
static void qword(uint64_t address, uint64_t value) { memcpy((void *)(uintptr_t)address, &value, 8); }
static void word(uint64_t address, uint32_t value) { memcpy((void *)(uintptr_t)address, &value, 4); }
static uint64_t type(const char *name, const char *space) {
    uint64_t klass = area(256);
    qword(klass+16, (uint64_t)(uintptr_t)name); qword(klass+24, (uint64_t)(uintptr_t)space); return klass;
}
static uint64_t object(const char *name, const char *space, size_t size) {
    uint64_t result = area(size); qword(result, type(name, space)); return result;
}
static uint64_t list(uint64_t object, unsigned count, unsigned width) {
    uint64_t items = area(32 + width * (count + 1));
    qword(items, width == 4 ? type("Single[]", "System") : type("KeyValuePair`2[]", "System.Collections.Generic"));
    qword(object+16, items); word(object+24, count); qword(items+24, count); return items;
}
static unsigned assertions;
static uint64_t string(const char *text) {
    size_t length = strlen(text);
    uint64_t result = object("String", "System", 24 + length * 2);
    word(result + 16, (uint32_t)length);
    for (size_t i = 0; i < length; i++) ((uint16_t *)(uintptr_t)(result + 20))[i] = text[i];
    return result;
}
static void expect(BOOL value, const char *message) {
    assertions++;
    if (!value) { fprintf(stderr, "Test failed: %s\n", message); exit(1); }
}
static NSDictionary *get_snapshot(void) {
    sample_bytes = 0; validated_types = [NSMutableSet set];
    return snapshot();
}
static BOOL rejected(void) {
    @try { (void)get_snapshot(); return NO; }
    @catch (NSException *error) { return [error.name isEqualToString:@"RejectedSnapshot"]; }
}

int main(void) {
    @autoreleasepool {
        expect(collector_lock(-1) == 74, "Open failure is not a second collector");
        char path[] = "/tmp/adc-lock-test.XXXXXX";
        int first = mkstemp(path), second = open(path, O_RDWR);
        unlink(path);
        expect(collector_lock(first) == 0 && collector_lock(second) == 75, "Only contention reports a busy collector");
        close(first);
        expect(collector_lock(second) == 0, "The next instance can lock after release");
        close(second);
        expect(collector_lock(second) == 74, "Other lock errors report file access failure");
        target_port = mach_task_self();
        uint64_t controller = object("BattleController", "Torappu.Battle", 800), klass = ptr(controller);
        uint64_t parent = type("SingletonMonoBehaviour`1", "Torappu"), singleton = area(8), clock = area(64);
        qword(klass+88, parent); qword(parent+184, singleton); qword(singleton, controller); qword(klass+184, clock);
        uint64_t root = klass; module_base = (uint64_t)(uintptr_t)&root - 0xbb23c58;
        uint64_t mode = object("AutoChessGameMode", "", 24), logger = object("BattleLogger", "Torappu.Battle", 64);
        uint64_t stats = object("BattleStats", "", 64), rows = object("ListDict`2", "Torappu", 48);
        qword(controller+16, area(16)); qword(controller+224, logger); qword(controller+352, area(16)); qword(controller+376, mode);
        qword(logger+24, controller); qword(logger+48, stats); qword(stats+48, rows);
        word(clock+20, 30); qword(clock+24, 1ULL<<32);
        uint64_t key = object("String", "System", 80), row = object("CharAdvancedStats", "", 64);
        const char *name = "char_test"; word(key+16, (uint32_t)strlen(name));
        for (size_t i=0; i<strlen(name); i++) ((uint16_t *)(uintptr_t)(key+20))[i] = name[i];
        uint64_t entries = list(rows, 1, 16); qword(entries+32, key); qword(entries+40, row);
        uint64_t damage = object("List`1", "System.Collections.Generic", 48), values = list(damage, 6, 4);
        qword(row+56, damage);
        float *slots = (float *)(uintptr_t)(values+32);
        slots[0] = -99; slots[1] = 350.8f; slots[2] = 200; slots[3] = 30; slots[4] = 750; slots[5] = 40;
        NSDictionary *sample = get_snapshot(), *counters = sample[@"operators"][@"char_test"];
        expect([sample[@"status"] isEqual:@"live"] && [sample[@"game_seconds"] doubleValue] == 1, "Valid clock and sample");
        for (unsigned side = 0; side <= 1; side++) {
            word(controller+24, side);
            NSData *json = [NSJSONSerialization dataWithJSONObject:get_snapshot() options:0 error:nil];
            NSDictionary *wire = [NSJSONSerialization JSONObjectWithData:json options:0 error:nil];
            id active = wire[@"battle_active"];
            expect(CFGetTypeID((__bridge CFTypeRef)active) == CFBooleanGetTypeID() && [active boolValue] == (side == 1),
                   "Preparation and battle flags serialize as JSON booleans for the Swift decoder");
        }
        word(controller+24, 2);
        expect(rejected(), "Unknown player side cannot start a preparation boundary");
        word(controller+24, 0);
        expect([counters[@"physical"] doubleValue] == (double)slots[1] && [counters[@"arts"] doubleValue] == 200 &&
               [counters[@"true_damage"] doubleValue] == 30 && [counters[@"elemental"] doubleValue] == 40 &&
               [counters[@"healing"] doubleValue] == 750, "Damage and healing stay separate; unused slot is ignored");
        uint64_t originalValues = ptr(values), originalRows = ptr(entries);
        qword(values, type("Int32[]", "System"));
        expect(rejected(), "A different six-slot array must not be accepted as counters");
        qword(values, originalValues);
        qword(entries, type("KeyValuePair`2[]", "Other"));
        expect(rejected(), "A mismatched character table namespace is rejected");
        qword(entries, originalRows);
        @try {
            ResourceList baseline = read_list(damage, DamageCounters);
            qword(values, type("Int32[]", "System"));
            same_list(damage, baseline, DamageCounters);
            expect(NO, "Revalidation must detect an in-place type change");
        } @catch (NSException *exception) {
            expect([exception.name isEqual:@"RejectedSnapshot"], "Array type is revalidated after use");
        }
        qword(values, originalValues);
        slots[4] = NAN; expect(rejected(), "NaN healing is rejected");
        slots[4] = -1; expect(rejected(), "Negative healing is rejected");
        slots[4] = INFINITY; expect(rejected(), "Infinite healing is rejected");
        slots[4] = 0; expect([get_snapshot()[@"operators"][@"char_test"][@"healing"] isEqual:@0], "Observed zero healing is preserved");
        slots[4] = 750;
        word(rows+24, 129); expect(rejected(), "Too many rows are rejected"); word(rows+24, 1);
        slots[1] = NAN; expect(rejected(), "NaN damage is rejected"); slots[1] = 350.8f;
        qword(values+24, 5); expect(rejected(), "Invalid array capacity is rejected"); qword(values+24, 6);
        qword(logger+24, stats); expect(rejected(), "A logger belonging to another controller is rejected"); qword(logger+24, controller);
        race_address = values+32; race_clock = clock+20;
        expect(rejected(), "A clock change during counter reads is rejected"); race_clock = 0;
        qword(controller+224, 0); expect([get_snapshot()[@"status"] isEqual:@"waiting"], "Missing logger is waiting, not zero damage"); qword(controller+224, logger);
        uint64_t native = ptr(controller+16);
        qword(controller+16, 1); qword(controller+224, 0);
        expect(rejected(), "A missing logger cannot mask an invalid controller");
        qword(controller+16, 0); qword(controller+224, stats);
        expect(rejected(), "A missing controller cannot mask an invalid logger");
        qword(controller+16, native); qword(controller+224, logger);
        NSString *token = get_snapshot()[@"battle_token"];
        qword(controller+376, object("AutoChessGameMode", "", 24));
        expect(token && ![token isEqual:get_snapshot()[@"battle_token"]], "Changing the mode starts a new group");
        qword(controller+376, mode);
        root = 0x20015091; expect([get_snapshot()[@"reason"] isEqual:@"battle_type_not_initialized"], "Lazy IL2CPP token is waiting"); root = klass;
        uint64_t originalModeClass = ptr(mode); qword(mode, type("OtherGameMode", ""));
        expect([get_snapshot()[@"reason"] isEqual:@"not_supported_autochess_mode"], "Other modes are not misinterpreted"); qword(mode, originalModeClass);
        word(rows+24, 2); qword(entries+24, 2); qword(entries+48, key); qword(entries+56, row);
        expect(rejected(), "Duplicate character keys are rejected");
        word(rows+24, 1); qword(entries+24, 1);
        uint64_t map = object("MapData", "Torappu", 32), grid = object("Int16[,]", "System", 48);
        uint64_t tiles = object("TileData[]", "Torappu", 80), dimensions = area(32);
        qword(controller+360, map); qword(controller+720, string("Activities/ACT3AUTOCHESS/fixture"));
        qword(map+16, grid); qword(map+24, tiles); qword(grid+16, dimensions); qword(grid+24, 6);
        qword(dimensions, 2); qword(dimensions+16, 3); qword(tiles+24, 6);
        uint64_t tileData[6];
        for (unsigned i=0; i<6; i++) {
            ((int16_t *)(uintptr_t)(grid+32))[i] = i;
            tileData[i] = object("TileData", "Torappu", 32); qword(tiles+32+i*8, tileData[i]);
        }
        word(tileData[4]+24, 1);
        uint64_t manager = object("UnitManager", "Torappu.Battle", 32), chars = object("UnorderedArray`1", "Torappu", 40);
        uint64_t items = object("Unit[]", "Torappu.Battle", 96), local = object("Character", "Torappu.Battle", 1024);
        uint64_t other = object("Character", "Torappu.Battle", 1024), trap = object("Trap", "Torappu.Battle", 64);
        uint64_t tile = object("Tile", "Torappu.Battle", 88); qword(tile+80, tileData[4]);
        qword(controller+704, manager); qword(manager+24, chars); qword(chars+16, items); word(chars+32, 3);
        qword(items+24, 8); qword(items+32, trap); qword(items+40, local); qword(items+48, other);
        word(local+32, 1); qword(local+328, key); qword(local+976, tile); word(other+32, 2);
        word(controller+24, 1);
        NSDictionary *board = get_snapshot()[@"board"];
        expect([board[@"units"] count] == 1 && [board[@"width"] isEqual:@3] && [board[@"height"] isEqual:@2], "The internal board candidate is side-filtered, without proof of local ownership");
        NSDictionary *unit = [board[@"units"] firstObject];
        expect([unit[@"col"] isEqual:@1] && [unit[@"row"] isEqual:@1] && [unit[@"height"] isEqual:@1], "Unique map cell and high-ground height are preserved");
        uint64_t unaligned = area(40) + 1;
        memcpy((void *)(uintptr_t)unaligned, (const void *)(uintptr_t)dimensions, 32);
        qword(grid+16, unaligned); sample = get_snapshot(); qword(grid+16, dimensions);
        expect(sample[@"board"] == nil && sample[@"interrupted_after"] == nil && [sample[@"operators"] count] == 1,
               "Misaligned board bounds omit only placement even with plausible contents");
        word(controller+24, 0); expect(get_snapshot()[@"board"] == nil, "Preparation does not show world labels"); word(controller+24, 1);
        word(chars+32, 1025); sample = get_snapshot();
        expect(sample[@"board"] == nil && [sample[@"operators"] count] == 1, "Invalid placement does not discard valid damage"); word(chars+32, 3);
        race_address = local+976; race_clock = chars+32; sample = get_snapshot(); race_clock = 0;
        expect(sample[@"board"] == nil && [sample[@"status"] isEqual:@"live"] && !sample[@"interrupted_after"],
               "A change confined to placement preserves counters and rate continuity"); word(chars+32, 3);
        race_address = local+976; race_clock = chars+32; clear_also = controller+24;
        sample = get_snapshot(); race_clock = clear_also = 0;
        expect(sample[@"board"] == nil && [sample[@"interrupted_after"] boolValue] && [sample[@"operators"] count] == 1,
               "An invalid placement cannot hide an observed interruption");
        word(chars+32, 3); word(controller+24, 1);
        race_address = local+976; race_clock = stats+48; switch_to_inactive = YES;
        sample = get_snapshot(); race_clock = 0; switch_to_inactive = NO; qword(stats+48, rows);
        expect(sample[@"board"] == nil && [sample[@"interrupted_after"] boolValue] &&
               !sample[@"reset_after"] && [sample[@"operators"] count] == 1,
               "Losing the counter table after acceptance breaks rates without inventing a rewind");
        word(clock+20, 240); switch_to_inactive = YES;
        race_address = local+976; race_clock = clock+20; sample = get_snapshot();
        race_clock = 0; switch_to_inactive = NO;
        expect(sample[@"board"] == nil && [sample[@"interrupted_after"] boolValue] &&
               [sample[@"reset_after"] boolValue] && [sample[@"frame"] intValue] == 240 && [sample[@"operators"] count] == 1,
               "A rewind after acceptance keeps the measured frame but interrupts the rate window");
        word(clock+20, 30);
        race_address = local+976; race_clock = clock+20; sample = get_snapshot(); race_clock = 0;
        expect(sample[@"board"] == nil && [sample[@"operators"][@"char_test"][@"healing"] doubleValue] == 750,
               "A clock tick during placement preserves previously validated damage and healing");
        uint32_t savedSide = u32(controller+24);
        expect(sample[@"interrupted_after"] == nil, "A clock tick alone does not invalidate activity");
        uint32_t savedState = u32(controller+552);
        race_address = local+976; race_clock = controller+552; sample = get_snapshot(); race_clock = 0;
        word(controller+552, savedState);
        expect(sample[@"board"] == nil && [sample[@"interrupted_after"] boolValue] && sample[@"reset_after"] == nil &&
               [sample[@"operators"][@"char_test"][@"healing"] doubleValue] == 750,
               "A state-only change after acceptance breaks the rate interval without discarding measured totals");
        switch_to_inactive = YES;
        race_address = local+976; race_clock = controller+24; sample = get_snapshot(); race_clock = 0;
        switch_to_inactive = NO;
        expect([sample[@"interrupted_after"] boolValue] && sample[@"board"] == nil &&
               [sample[@"operators"][@"char_test"][@"healing"] doubleValue] == 750,
               "An observed inactive interval keeps the accepted counters but breaks rates");
        word(controller+24, savedSide);
        race_address = local+976; race_clock = controller+24; sample = get_snapshot(); race_clock = 0;
        expect(sample[@"board"] == nil && [sample[@"status"] isEqual:@"live"],
               "A phase change during placement omits labels without losing the accepted counters");
        word(controller+24, savedSide);
        word(controller+552, 3); expect(get_snapshot()[@"board"] == nil, "Settlement never carries stale unit positions");
        printf("Passed %u native collector assertions\n", assertions);
    }
    return 0;
}
