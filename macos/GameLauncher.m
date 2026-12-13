#import <Foundation/Foundation.h>
#import "GameWindowLayout.h"
#include <mach-o/dyld.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <sys/file.h>
#include <unistd.h>

extern void ConfigureResourceView(const char *private_path, const char *original_path);

// Unity's documented UnityFramework entry points. No game code or memory patch.
@interface NSObject (DamageProbeUnityEntry)
+ (id)getInstance;
- (id)appController;
- (void)setExecuteHeader:(const struct mach_header *)header;
- (void)setDataBundleId:(const char *)identifier;
- (void)runUIApplicationMainWithArgc:(int)argc argv:(char **)argv;
@end

static BOOL verifySharedResources(NSBundle *app) {
    NSString *root = [app objectForInfoDictionaryKey:@"DamageProbeSharedResourceRoot"];
    NSString *manifest = [app objectForInfoDictionaryKey:@"DamageProbeResourceManifest"];
    if (!root) return YES;
    if (![root hasSuffix:@"/Library/Containers/com.hypergryph.arknights/Data/Documents/Bundles"] ||
        !manifest || ![manifest.lastPathComponent isEqualToString:manifest]) return NO;
    NSString *source = [root stringByAppendingPathComponent:manifest];
    int fd = open(source.fileSystemRepresentation, O_RDONLY | O_NOFOLLOW);
    if (fd < 0) {
        fprintf(stderr, "DamageProbe: shared_resource_read_denied errno=%d\n", errno);
        return NO;
    }
    unsigned char byte = 0;
    ssize_t readBytes = read(fd, &byte, 1);
    close(fd);
    if (readBytes != 1) return NO;
    // Request a write-capable descriptor without writing or truncating anything.
    // Refuse to run if the sandbox would let this copy modify the source file.
    fd = open(source.fileSystemRepresentation, O_WRONLY | O_NOFOLLOW);
    int writeError = errno;
    if (fd >= 0) {
        close(fd);
        fprintf(stderr, "DamageProbe: shared_resource_write_protection_missing\n");
        return NO;
    }
    if (writeError != EPERM && writeError != EACCES) return NO;
    fprintf(stderr, "DamageProbe: shared_resource_read_ok write_denied_errno=%d\n", writeError);
    return YES;
}

static NSBundle *registerSharedDataBundle(NSBundle *app) {
    NSString *sourcePath = [app objectForInfoDictionaryKey:@"DamageProbeDataBundlePath"];
    if (!sourcePath) return app;
    NSBundle *source = [NSBundle bundleWithPath:sourcePath];
    if (![source.bundleIdentifier isEqualToString:@"com.hypergryph.arknights"] ||
        ![[source objectForInfoDictionaryKey:@"CFBundleShortVersionString"] isEqualToString:@"2.8.01"])
        return nil;
    // Register the resource bundle without loading its encrypted executable.
    NSBundle *lookup = [NSBundle bundleWithIdentifier:source.bundleIdentifier];
    if (![lookup.bundlePath isEqualToString:source.bundlePath] || source.loaded) return nil;
    NSString *metadata = [source.bundlePath stringByAppendingPathComponent:@"Data/Managed/Metadata/global-metadata.dat"];
    int fd = open(metadata.fileSystemRepresentation, O_RDONLY | O_NOFOLLOW);
    if (fd < 0) return nil;
    unsigned char bytes[4]; ssize_t length = read(fd, bytes, sizeof(bytes)); close(fd);
    if (length != sizeof(bytes) || memcmp(bytes, "\xaf\x1b\xb1\xfa", 4)) return nil;
    fd = open(metadata.fileSystemRepresentation, O_WRONLY | O_NOFOLLOW);
    int error = errno;
    if (fd >= 0) { close(fd); return nil; }
    if (error != EPERM && error != EACCES) return nil;
    fprintf(stderr, "DamageProbe: original_bundle_data_read_ok write_denied_errno=%d executable_loaded=0\n", error);
    return source;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        NSBundle *app = NSBundle.mainBundle;
        NSString *expected = @"local.arknights.damageprobe.catalyst.20261207";
        if (![app.bundleIdentifier isEqualToString:expected]) {
            fprintf(stderr, "Unexpected experiment bundle identifier\n");
            return 64;
        }
        // Take the lock before any resource access that can wait for a TCC
        // prompt. Launch Services cannot discover a UIKit app until it starts.
        NSString *lockPath = [NSHomeDirectory() stringByAppendingPathComponent:@"Library/Application Support/DPS/client.lock"];
        [[NSFileManager defaultManager] createDirectoryAtPath:lockPath.stringByDeletingLastPathComponent
                                  withIntermediateDirectories:YES attributes:nil error:nil];
        int instanceLock = open(lockPath.fileSystemRepresentation, O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (instanceLock < 0 || flock(instanceLock, LOCK_EX | LOCK_NB) != 0) return 75;
        fprintf(stderr, "DamageProbe: entered independent Catalyst launcher\n");
        fprintf(stderr, "DamageProbe: home=%s\n", NSHomeDirectory().UTF8String);
        if (!verifySharedResources(app)) return 68;
        NSBundle *dataBundle = registerSharedDataBundle(app);
        if (!dataBundle) return 69;
        NSString *sharedRoot = [app objectForInfoDictionaryKey:@"DamageProbeSharedResourceRoot"];
        if (sharedRoot) {
            NSString *privateRoot = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/Bundles"];
            ConfigureResourceView(privateRoot.fileSystemRepresentation, sharedRoot.fileSystemRepresentation);
        }
        NSString *path = [app.bundlePath stringByAppendingPathComponent:
                          @"Frameworks/UnityFramework.framework"];
        NSBundle *framework = [NSBundle bundleWithPath:path];
        NSError *error = nil;
        if (!framework || ![framework loadAndReturnError:&error]) {
            fprintf(stderr, "DamageProbe: UnityFramework load failed: %s\n",
                    error.description.UTF8String ?: "bundle not found");
            return 65;
        }
        Class entry = framework.principalClass;
        if (![entry respondsToSelector:@selector(getInstance)]) {
            fprintf(stderr, "DamageProbe: UnityFramework entry unavailable\n");
            return 66;
        }
        id unity = [entry getInstance];
        if (!unity || ![unity respondsToSelector:@selector(setExecuteHeader:)] ||
            ![unity respondsToSelector:@selector(setDataBundleId:)] ||
            ![unity respondsToSelector:@selector(runUIApplicationMainWithArgc:argv:)]) {
            fprintf(stderr, "DamageProbe: UnityFramework entry is incompatible\n");
            return 67;
        }
        [unity setExecuteHeader:_dyld_get_image_header(0)];
        // Unity locates Data in a registered bundle; no external bundle symlink
        // is needed, so macOS strict signature verification remains available.
        [unity setDataBundleId:dataBundle.bundleIdentifier.UTF8String];
        fprintf(stderr, "DamageProbe: entering Unity UIApplication main\n");
        fflush(stderr);
        InstallGameWindowLayout();
        [unity runUIApplicationMainWithArgc:argc argv:argv];
        close(instanceLock);
        return 0;
    }
}
